//! The sends a client may ask for again (an op's key), and the connection
//! whose client waits for each op's answer (a hello's answer). Rust-only.
//!
//! A client that heard nothing back can't tell a lost send from a lost
//! answer, so it sends again under the same key: a message this session
//! holds or has handed its agent is answered as taken and not done twice.
//! Only the key counts, never the text. A key is remembered once its
//! message can't be lost:
//!
//! - queued, it's in info.json, which the next host takes the queue from;
//! - handed over, at once or from the queue, the agent has answered since,
//!   and so has read it. Before that an agent or a host that goes takes the
//!   key with it, and the message sent again runs: said twice, at worst,
//!   never lost.
//!
//! A message taken off the queue is let go of: sent again, it's a new one.

use std::collections::VecDeque;
use std::io::BufReader;

use serde::{Deserialize, Serialize};

use super::*;

/// How many keys are remembered, the newest.
const KEYS_MOST: usize = 200;

/// How far a send with a key has come.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Step {
    /// Its client's op is still being done.
    Taking,
    /// It waits in the queue: on disk, as the queue is.
    Queued,
    /// The agent has it, and hasn't answered since: not on disk.
    Handed,
    /// The agent has read it: on disk.
    #[default]
    Kept,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Key {
    key: String,
    /// Its text's hash, to find it in the queue.
    text: u64,
    #[serde(default)]
    step: Step,
}

/// The keys of the sends taken, oldest first.
#[derive(Default)]
pub(super) struct Taken(VecDeque<Key>);

fn file(id: &str) -> PathBuf {
    dir(id).join("taken.json")
}

/// FNV-1a: the same in every build of rush.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)
    })
}

impl Taken {
    /// The keys session id's last host left.
    pub(super) fn load(id: &str) -> Taken {
        let b = std::fs::read(file(id)).unwrap_or_default();
        Taken(serde_json::from_slice(&b).unwrap_or_default())
    }

    fn save(&self, id: &str) {
        let safe = |k: &&Key| matches!(k.step, Step::Queued | Step::Kept);
        let safe: Vec<&Key> = self.0.iter().filter(safe).collect();
        if let Ok(b) = serde_json::to_vec(&safe) {
            let _ = crate::json::write_atomic(&file(id), &b);
        }
    }

    /// Tells the messages that wait in queue from those handed over, as the
    /// queue has just been written.
    pub(super) fn settle(&mut self, id: &str, queue: &[String]) {
        let open = |k: &Key| matches!(k.step, Step::Queued | Step::Handed);
        if !self.0.iter().any(open) {
            return;
        }
        let waits: Vec<u64> = queue.iter().map(|t| hash(t)).collect();
        let mut any = false;
        for k in self.0.iter_mut().filter(|k| open(k)) {
            let step = if waits.contains(&k.text) {
                Step::Queued
            } else {
                Step::Handed
            };
            any |= std::mem::replace(&mut k.step, step) != step;
        }
        if any {
            self.save(id);
        }
    }

    /// The agent answered: it has read what it was handed.
    pub(super) fn heard(&mut self, id: &str) {
        let mut any = false;
        for k in self.0.iter_mut().filter(|k| k.step == Step::Handed) {
            (k.step, any) = (Step::Kept, true);
        }
        if any {
            self.save(id);
        }
    }

    /// The agent has gone: what it was handed and said nothing after may
    /// not have been read.
    pub(super) fn unheard(&mut self) {
        self.0.retain(|k| k.step != Step::Handed);
    }

    fn queued(&mut self, text: &str) -> Option<usize> {
        let h = hash(text);
        let mut ks = self.0.iter();
        ks.rposition(|k| k.step == Step::Queued && k.text == h)
    }

    /// A queued message was taken off the queue.
    pub(super) fn off_queue(&mut self, id: &str, text: &str) {
        if let Some(i) = self.queued(text) {
            self.0.remove(i);
            self.save(id);
        }
    }

    /// A queued message's text is now to.
    pub(super) fn retext(&mut self, id: &str, text: &str, to: &str) {
        if let Some(i) = self.queued(text) {
            self.0[i].text = hash(to);
            self.save(id);
        }
    }
}

impl Host {
    /// Does send, a send of text, unless its key says it's been taken.
    pub(super) fn once(
        &self,
        key: &str,
        text: &str,
        send: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if key.is_empty() {
            return send();
        }
        {
            let mut st = self.lock();
            match st.taken.0.iter().find(|k| k.key == key).map(|k| k.step) {
                Some(Step::Taking) => return Err("that message is still being taken".into()),
                Some(_) => {
                    self.event(&st, "send-again", json!({"key": key, "text": clip(text)}));
                    return Ok(());
                }
                None => st.taken.0.push_back(Key {
                    key: key.into(),
                    text: hash(text),
                    step: Step::Taking,
                }),
            }
        }
        let r = send();
        let mut st = self.lock();
        let (id, queue) = (st.cfg.id.clone(), st.info.queue.clone());
        let t = &mut st.taken;
        let Some(i) = t.0.iter().rposition(|k| k.key == key) else {
            return r;
        };
        if r.is_err() {
            t.0.remove(i);
            return r;
        }
        t.0[i].step = Step::Handed;
        while t.0.len() > KEYS_MOST {
            t.0.pop_front();
        }
        t.settle(&id, &queue);
        r
    }

    /// Serves a client that waits for each op's answer: a reply line once
    /// it's done, or why not. Nothing else is sent it, and no other thread
    /// is needed. One that has gone gave up on its op, which isn't done.
    pub(super) fn answer(&self, mut nc: UnixStream, mut ops: BufReader<UnixStream>) {
        let mut line = Vec::new();
        loop {
            line.clear();
            if !matches!(ops.read_until(b'\n', &mut line), Ok(n) if n > 0)
                || ops.buffer().is_empty() && gone(&nc)
            {
                return;
            }
            let (id, r) = match Op::parse(&line) {
                Ok(o) => (o.id.clone(), self.do_op(o)),
                Err(e) => (String::new(), Err(e.to_string())),
            };
            let mut b = lines::reply_line(&id, None, r.as_ref().err().map_or("", String::as_str));
            b.push(b'\n');
            if nc.write_all(&b).is_err() {
                return;
            }
        }
    }
}

/// Whether the other end of nc has closed.
fn gone(nc: &UnixStream) -> bool {
    use std::os::fd::AsRawFd;
    let mut b = 0u8;
    // SAFETY: looks at one byte of our own socket, waiting for none.
    let n = unsafe {
        libc::recv(
            nc.as_raw_fd(),
            (&raw mut b).cast(),
            1,
            libc::MSG_PEEK | libc::MSG_DONTWAIT,
        )
    };
    n == 0
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Kept, host, with_conn};
    use super::*;
    use crate::testing::Home;

    /// A host with an agent at rest, and the agent.
    fn resting(id: &str) -> (Host, Arc<Kept>) {
        let h = host(Config {
            id: id.into(),
            kind: "fake".into(),
            ..Config::default()
        });
        let c = Arc::new(Kept::default());
        with_conn(&h, c.clone());
        (h, c)
    }

    fn send(text: &str, key: &str) -> Op {
        let mut o = Op::named("send");
        (o.text, o.key) = (text.into(), key.into());
        o
    }

    fn got(c: &Kept) -> Vec<String> {
        let g = c.got.lock().unwrap();
        g.iter().map(|i| i.text.clone()).collect()
    }

    fn queue(h: &Host) -> Vec<String> {
        h.lock().info.queue.clone()
    }

    fn answers(h: &Host) {
        says(
            h,
            Event::Message(event::Message {
                role: "assistant".into(),
                ..event::Message::default()
            }),
        );
    }

    /// The keys on disk: what the next host remembers.
    fn on_disk(id: &str) -> Vec<String> {
        Taken::load(id).0.into_iter().map(|k| k.key).collect()
    }

    fn says(h: &Host, ev: Event) {
        let key = h.lock().conn_key;
        h.take(Msg::Event(key, ev), &mut HashSet::new());
    }

    // The same key again does nothing, handed over or queued; another key
    // runs with the very same text, and a send with none always does.
    #[test]
    fn a_key_is_done_once() {
        let _home = Home::new();
        let (h, c) = resting("taken1");
        for _ in 0..3 {
            h.do_op(send("yes", "a")).unwrap();
        }
        assert_eq!((got(&c), queue(&h).len()), (vec!["yes".to_string()], 0));
        for _ in 0..3 {
            h.do_op(send("yes", "b")).unwrap();
        }
        assert_eq!((got(&c).len(), queue(&h)), (1, vec!["yes".to_string()]));
        h.do_op(send("yes", "")).unwrap();
        h.do_op(send("yes", "")).unwrap();
        assert_eq!(queue(&h).len(), 3);
    }

    // A queued message is on disk with its queue at once. One handed over
    // is the next host's to refuse only once the agent said something: the
    // agent may not have read it before.
    #[test]
    fn the_next_host_knows_what_cannot_be_lost() {
        let _home = Home::new();
        let (h, c) = resting("taken2");
        h.do_op(send("one", "a")).unwrap();
        assert!(on_disk("taken2").is_empty());
        h.do_op(send("two", "b")).unwrap();
        assert_eq!(on_disk("taken2"), ["b"]);
        assert_eq!(
            crate::client::read_info_file("taken2").unwrap().queue,
            ["two"]
        );
        // Its start isn't its answer.
        says(&h, Event::Init(Box::default()));
        assert_eq!(on_disk("taken2"), ["b"]);
        answers(&h);
        assert_eq!(on_disk("taken2"), ["a", "b"]);

        let (h, c2) = resting("taken2");
        h.do_op(send("one", "a")).unwrap();
        assert!(got(&c2).is_empty() && queue(&h).is_empty());
        h.do_op(send("one", "c")).unwrap();
        assert_eq!((got(&c2).len(), got(&c).len()), (1, 1));
    }

    // An agent that went before it said anything may not have read its
    // message, and one refused was never taken: sent again, they run.
    #[test]
    fn a_message_that_may_be_lost_runs_again() {
        let _home = Home::new();
        let (h, _c) = resting("taken3");
        h.do_op(send("one", "a")).unwrap();
        let key = h.lock().conn_key;
        h.take(Msg::Ended(key, None), &mut HashSet::new());
        let c = Arc::new(Kept::default());
        with_conn(&h, c.clone());
        h.do_op(send("one", "a")).unwrap();
        assert_eq!(got(&c), ["one"]);

        h.lock().info.sleeping = true;
        h.lock().info.state = "idle".into();
        assert!(h.do_op(send("two", "b")).is_err());
        h.lock().info.sleeping = false;
        h.do_op(send("two", "b")).unwrap();
        assert_eq!(got(&c), ["one", "two"]);
    }

    // One handed over from the queue is as unread as one handed over at
    // once until the agent answers.
    #[test]
    fn a_queued_message_handed_over_unread_runs_again() {
        let _home = Home::new();
        let (h, c) = resting("taken7");
        h.do_op(send("one", "a")).unwrap();
        answers(&h);
        h.do_op(send("two", "b")).unwrap();
        says(&h, Event::TurnEnd(event::TurnEnd::default()));
        assert_eq!(
            (got(&c), queue(&h).len()),
            (vec!["one".into(), "two".into()], 0)
        );
        assert_eq!(on_disk("taken7"), ["a"]);
        let key = h.lock().conn_key;
        h.take(Msg::Ended(key, None), &mut HashSet::new());
        let c = Arc::new(Kept::default());
        with_conn(&h, c.clone());
        h.do_op(send("two", "b")).unwrap();
        assert_eq!(got(&c), ["two"]);
        answers(&h);
        assert_eq!(on_disk("taken7"), ["a", "b"]);
    }

    // The next host keeps the keys of the queue it took over, and lets go
    // of one whose message the last host had just handed over.
    #[test]
    fn a_queued_key_goes_with_its_queue() {
        let _home = Home::new();
        let (h, _c) = resting("taken8");
        h.do_op(send("one", "a")).unwrap();
        answers(&h);
        for (text, key) in [("two", "b"), ("three", "c"), ("four", "d"), ("five", "e")] {
            h.do_op(send(text, key)).unwrap();
        }
        let mut o = Op::named("queue_edit");
        (o.index, o.text) = (0, "2".into());
        h.do_op(o).unwrap();
        let mut o = Op::named("queue_merge");
        o.index = 1;
        h.do_op(o).unwrap();
        assert_eq!(queue(&h), ["2", "three\n\nfour", "five"]);
        let mut t = Taken::load("taken8");
        t.settle("taken8", &["2".into(), "three\n\nfour".into()]);
        t.unheard();
        let left: Vec<String> = t.0.into_iter().map(|k| k.key).collect();
        assert_eq!(left, ["a", "b", "c", "d"]);
    }

    // Taken off the queue, a message is let go of: sent again it's new.
    #[test]
    fn a_message_taken_off_the_queue_can_come_again() {
        let _home = Home::new();
        let (h, _c) = resting("taken4");
        h.do_op(send("go", "a")).unwrap();
        answers(&h);
        h.do_op(send("yes", "b")).unwrap();
        let mut o = Op::named("queue_remove");
        o.was = "yes".into();
        h.do_op(o).unwrap();
        assert!(queue(&h).is_empty());
        assert_eq!(on_disk("taken4"), ["a"]);
        h.do_op(send("yes", "b")).unwrap();
        assert_eq!(queue(&h), ["yes"]);
    }

    // Only so many are remembered, the newest.
    #[test]
    fn the_oldest_keys_go() {
        let _home = Home::new();
        let (h, _c) = resting("taken5");
        for i in 0..=KEYS_MOST {
            h.do_op(send("m", &i.to_string())).unwrap();
        }
        assert_eq!(h.lock().taken.0.len(), KEYS_MOST);
        assert_eq!(h.lock().taken.0[0].key, "1");
    }

    // Each op is answered once it's done, or with why it wasn't; one whose
    // client has gone before it's read isn't done.
    #[test]
    fn each_op_is_answered() {
        let _home = Home::new();
        let (h, c) = resting("taken6");
        let serve = |lines: &[Op], leaves: bool| {
            let (a, mut b) = UnixStream::pair().unwrap();
            let mut hi = Op::named("hello");
            (hi.proto, hi.answer) = (PROTO, true);
            for o in std::iter::once(&hi).chain(lines) {
                b.write_all(&crate::json::line(o)).unwrap();
                b.write_all(b"\n").unwrap();
            }
            if leaves {
                drop(b);
                h.serve(a);
                return Vec::new();
            }
            b.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            std::thread::scope(|s| {
                s.spawn(|| h.serve(a));
                let r = BufReader::new(b.try_clone().unwrap());
                let got = r
                    .lines()
                    .take(lines.len())
                    .map(|l| serde_json::from_str::<Value>(&l.unwrap()).unwrap())
                    .collect();
                b.shutdown(std::net::Shutdown::Both).unwrap();
                got
            })
        };
        let mut o = Op::named("queue_remove");
        o.was = "nothing like it".into();
        let r = serve(&[send("hi", "a"), o], false);
        assert_eq!(r[0]["type"], lines::TYPE_REPLY);
        assert_eq!(r[0]["error"], "");
        assert_eq!(r[1]["error"], "that message has already been sent");
        assert_eq!(got(&c), ["hi"]);
        serve(&[send("late", "b")], true);
        assert!(queue(&h).is_empty(), "done for a client that had gone");
    }
}
