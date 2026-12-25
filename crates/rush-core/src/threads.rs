//! Starting a thread when the system may refuse one. A container or a small
//! computer with its task limit reached answers EAGAIN, and
//! [`std::thread::spawn`] panics on it: in a session's host that ends the
//! thread that takes what the agent says. Here a refusal is an error, or
//! what was to run is kept and tried again, so nothing handed over is lost.

use std::any::Any;
use std::cell::Cell;
use std::collections::HashMap;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, RwLock};
use std::thread::{Builder, JoinHandle};
use std::time::{Duration, Instant};

/// What a thread runs, once.
pub type Job = Box<dyn FnOnce() + Send>;

/// How long after a refusal a thread is asked for again.
pub const RETRY: Duration = Duration::from_secs(1);

/// How often a refusal is reported for one thread's name: while the limit
/// is reached every start is refused, several a second.
const REPORT_EVERY: Duration = Duration::from_secs(60);

/// How long [`soon`] waits for a thread where nothing tries again later.
const WAIT: Duration = Duration::from_secs(2);

thread_local! {
    static REFUSED: Cell<bool> = const { Cell::new(false) };
}

/// Refuses every thread asked for on this thread, as a system out of them
/// does: for tests.
#[doc(hidden)]
pub fn refuse_here(on: bool) {
    REFUSED.set(on);
}

/// Starts f on a thread called name, with a stack of stack bytes (0: as
/// large as std's). An error, never a panic, when the system refuses.
pub fn spawn<T: Send + 'static>(
    name: &str,
    stack: usize,
    f: impl FnOnce() -> T + Send + 'static,
) -> io::Result<JoinHandle<T>> {
    if REFUSED.get() {
        return Err(io::Error::from_raw_os_error(again()));
    }
    let mut b = Builder::new().name(name.into());
    if stack > 0 {
        b = b.stack_size(stack);
    }
    b.spawn(f)
}

/// EAGAIN, what pthread_create answers at the task limit.
const fn again() -> i32 {
    if cfg!(target_os = "linux") { 11 } else { 35 }
}

/// Whether err, an error's text, says the system had no room for one more
/// process or thread (EAGAIN, or ENOMEM as it forks): it may have a moment
/// later, so what failed is worth trying again as it was.
pub fn no_room(err: &str) -> bool {
    [again(), ENOMEM]
        .iter()
        .any(|n| err.contains(&format!("(os error {n})")))
}

const ENOMEM: i32 = 12;

/// Starts a process with start, trying again for up to most while the
/// system has no room for one. It waits on the caller's thread.
pub fn patiently<T>(most: Duration, mut start: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let end = Instant::now() + most;
    loop {
        match start() {
            Err(e) if no_room(&e.to_string()) && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(250).min(most));
            }
            r => return r,
        }
    }
}

/// A thread the system refused, and what it was to run.
pub struct Refused {
    pub name: String,
    pub err: io::Error,
    pub job: Job,
}

impl Refused {
    /// Runs the job once a thread can be had (see [`soon`]); the refusal.
    pub fn later(self) -> io::Error {
        let err = io::Error::new(self.err.kind(), self.err.to_string());
        self.retry();
        err
    }

    fn retry(self) {
        report("thread-refused", &self.name, &self.err.to_string());
        let after = FALLBACK
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|f| f.after.clone());
        let Refused { name, mut job, .. } = self;
        if let Some(after) = after {
            after(RETRY, Box::new(move || soon(&name, job)));
            return;
        }
        let end = Instant::now() + WAIT;
        while Instant::now() < end {
            std::thread::sleep(Duration::from_millis(50));
            match start(&name, job) {
                Ok(()) => return,
                Err(r) => job = r.job,
            }
        }
        job();
    }
}

/// Starts job on a thread called name; refused one, the job is handed back.
pub fn start(name: &str, job: impl FnOnce() + Send + 'static) -> Result<(), Refused> {
    let kept: Arc<Mutex<Option<Job>>> = Arc::new(Mutex::new(Some(Box::new(job))));
    let mine = kept.clone();
    let take = |k: &Mutex<Option<Job>>| k.lock().unwrap_or_else(|e| e.into_inner()).take();
    match spawn(name, 0, move || {
        if let Some(job) = take(&mine) {
            job();
        }
    }) {
        Ok(_) => Ok(()),
        Err(err) => Err(Refused {
            name: name.into(),
            err,
            job: take(&kept).unwrap_or_else(|| Box::new(|| ())),
        }),
    }
}

/// Runs job on a thread called name, now or as soon as one can be had: job
/// always runs. Where the process set no [`fallback`], a refusal is waited
/// out here for a moment and job then runs on the caller's thread, so it
/// mustn't need a lock the caller holds.
pub fn soon(name: &str, job: impl FnOnce() + Send + 'static) {
    if let Err(r) = start(name, job) {
        r.retry();
    }
}

/// As [`soon`], for a job that lasts (a connection's reader), which must
/// never hold up the caller: where the process set no [`fallback`] and none
/// can be had within a moment, job is dropped and the refusal returned.
pub fn lasting(name: &str, job: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let Err(mut r) = start(name, job) else {
        return Ok(());
    };
    if FALLBACK.read().unwrap_or_else(|e| e.into_inner()).is_some() {
        r.retry();
        return Ok(());
    }
    let end = Instant::now() + WAIT;
    while Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        match start(name, r.job) {
            Ok(()) => return Ok(()),
            Err(again) => r = again,
        }
    }
    Err(r.err)
}

type After = Arc<dyn Fn(Duration, Job) + Send + Sync>;
type Report = Arc<dyn Fn(&str, &str, &str) + Send + Sync>;

struct Fallback {
    after: After,
    report: Report,
}

static FALLBACK: RwLock<Option<Fallback>> = RwLock::new(None);

/// What a long-lived process does about a refusal: after runs a job once a
/// time has passed, on a thread it already has; report logs an event of a
/// kind about the thread called name, with what was said.
pub fn fallback(
    after: impl Fn(Duration, Job) + Send + Sync + 'static,
    report: impl Fn(&str, &str, &str) + Send + Sync + 'static,
) {
    *FALLBACK.write().unwrap_or_else(|e| e.into_inner()) = Some(Fallback {
        after: Arc::new(after),
        report: Arc::new(report),
    });
}

/// Whether kind is to be said of name now: once a REPORT_EVERY.
pub fn report_due(kind: &str, name: &str) -> bool {
    static SAID: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let said = said.get_or_insert_with(HashMap::new);
    let key = format!("{kind} {name}");
    if said.get(&key).is_some_and(|at| at.elapsed() < REPORT_EVERY) {
        return false;
    }
    said.insert(key, Instant::now());
    true
}

fn report(kind: &str, name: &str, text: &str) {
    let f = FALLBACK
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|f| f.report.clone());
    if let Some(f) = f
        && report_due(kind, name)
    {
        f(kind, name, text);
    }
}

/// Runs f, one piece of a loop's work on the thread called name: a panic in
/// it is reported and ends that piece only, None, so the loop goes on.
pub fn piece<T>(name: &str, f: impl FnOnce() -> T) -> Option<T> {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(v) => Some(v),
        Err(p) => {
            report("thread-panicked", name, &panic_text(&*p));
            None
        }
    }
}

/// What a panic said.
pub fn panic_text(p: &(dyn Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic".into())
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;

    use super::*;

    // Refused, a start is an error and hands back what was to run.
    #[test]
    fn a_refused_start_hands_the_job_back() {
        let (tx, rx) = channel();
        refuse_here(true);
        let r = start("t", move || tx.send(1).unwrap());
        refuse_here(false);
        let Err(r) = r else { panic!("not refused") };
        assert_eq!(r.err.kind(), io::ErrorKind::WouldBlock);
        assert!(rx.try_recv().is_err());
        (r.job)();
        assert_eq!(rx.recv().unwrap(), 1);
    }

    // A process the system has no room for is tried again; any other error
    // is the caller's at once.
    #[test]
    fn a_process_waits_for_room() {
        let mut n = 0;
        let r = patiently(Duration::from_secs(10), || {
            n += 1;
            if n < 3 {
                return Err(io::Error::from_raw_os_error(again()));
            }
            Ok(n)
        });
        assert_eq!(r.unwrap(), 3);
        let e = patiently(Duration::from_secs(10), || {
            Err::<(), _>(io::Error::from_raw_os_error(2))
        });
        assert_eq!(e.unwrap_err().raw_os_error(), Some(2));
        let e = patiently(Duration::ZERO, || {
            Err::<(), _>(io::Error::from_raw_os_error(ENOMEM))
        });
        assert!(no_room(&e.unwrap_err().to_string()));
    }

    // A job runs whatever the system says: later where the process tries
    // again, else on the caller's thread.
    #[test]
    fn soon_never_loses_a_job() {
        let (tx, rx) = channel();
        let t = tx.clone();
        refuse_here(true);
        soon("alone", move || t.send(1).unwrap());
        assert_eq!(rx.try_recv(), Ok(1), "run here");
        let (jobs, waiting) = channel();
        let (said_tx, said) = channel();
        let (jobs, said_tx) = (Mutex::new(jobs), Mutex::new(said_tx));
        fallback(
            move |_, j| jobs.lock().unwrap().send(j).unwrap(),
            move |kind, name, _| {
                let _ = said_tx.lock().unwrap().send(format!("{kind} {name}"));
            },
        );
        for n in [2, 3] {
            let t = tx.clone();
            soon("helped", move || t.send(n).unwrap());
        }
        assert!(rx.try_recv().is_err(), "waits for a thread");
        refuse_here(false);
        while let Ok(j) = waiting.try_recv() {
            j();
        }
        let mut got = [rx.recv().unwrap(), rx.recv().unwrap()];
        got.sort();
        assert_eq!(got, [2, 3]);
        assert_eq!(
            said.try_iter().collect::<Vec<_>>(),
            ["thread-refused helped"]
        );
        assert_eq!(piece("loop", || panic!("no")), None::<()>);
        assert_eq!(
            said.try_iter().collect::<Vec<_>>(),
            ["thread-panicked loop"]
        );
        *FALLBACK.write().unwrap() = None;
    }
}
