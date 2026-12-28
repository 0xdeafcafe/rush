//! The screen's threads ahead of the machine's other work. A CLI's
//! threads run at macOS's default priority, the same as every compiler an
//! agent starts, so with a few builds going rush waited its turn behind
//! them for each frame and keystroke. Asking for the user-interactive
//! class isn't enough: macOS takes it from a program that isn't an app,
//! says yes, and leaves the priority where it was (31). Setting the
//! priority itself works. Against 40 busy programs on 10 cores, a frame's
//! p95 went from 111 ms to 9 ms.
//!
//! A program started from a raised thread starts at the default; a thread
//! made by one doesn't, so each new thread goes back to the default class
//! as it starts ([`lower_new_threads`]). What's housekeeping still puts
//! itself in the background after (rush_sys::qos::background).

/// The priority of an app's main thread, the terminal's own too.
#[cfg(target_os = "macos")]
const SCREEN: libc::c_int = 47;

/// Puts the calling thread ahead, as an app's main thread is; elsewhere
/// than on macOS does nothing.
pub(crate) fn interactive() {
    #[cfg(target_os = "macos")]
    // SAFETY: both take the calling thread and plain values; param is
    // written by the first before the second reads it.
    unsafe {
        lower_new_threads();
        let (mut policy, mut param) = (0, std::mem::zeroed::<libc::sched_param>());
        let me = libc::pthread_self();
        if libc::pthread_getschedparam(me, &mut policy, &mut param) == 0 {
            param.sched_priority = SCREEN;
            libc::pthread_setschedparam(me, policy, &param);
        }
    }
}

/// From here on, every thread this program makes starts in the default
/// class, whoever makes it.
#[cfg(target_os = "macos")]
fn lower_new_threads() {
    use std::sync::OnceLock;
    type Hook = libc::pthread_introspection_hook_t;
    /// The hook there was, if any: it's called after ours.
    static BEFORE: OnceLock<Option<Hook>> = OnceLock::new();

    extern "C" fn started(
        event: libc::c_uint,
        thread: libc::pthread_t,
        addr: *mut libc::c_void,
        size: libc::size_t,
    ) {
        if event == libc::PTHREAD_INTROSPECTION_THREAD_START {
            // SAFETY: called on the new thread, before its own code.
            unsafe {
                libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_DEFAULT, 0);
            }
        }
        if let Some(Some(f)) = BEFORE.get() {
            f(event, thread, addr, size);
        }
    }

    BEFORE.get_or_init(|| {
        // SAFETY: started keeps nothing and is there for good. The hook
        // it gives back is null when there was none, which libc's type
        // (a bare fn) can't say: it's the size of an Option of one.
        unsafe {
            type Install = unsafe extern "C" fn(Hook) -> Option<Hook>;
            let install: Install =
                std::mem::transmute(libc::pthread_introspection_hook_install as *const ());
            install(started)
        }
    });
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    fn priority() -> libc::c_int {
        // SAFETY: param is written before it's read.
        unsafe {
            let (mut policy, mut param) = (0, std::mem::zeroed::<libc::sched_param>());
            libc::pthread_getschedparam(libc::pthread_self(), &mut policy, &mut param);
            param.sched_priority
        }
    }

    fn class() -> libc::qos_class_t {
        // SAFETY: class is written before it's read.
        unsafe {
            let (mut class, mut rel) = (libc::qos_class_t::QOS_CLASS_UNSPECIFIED, 0);
            libc::pthread_get_qos_class_np(libc::pthread_self(), &mut class, &mut rel);
            class
        }
    }

    #[test]
    fn the_screen_goes_ahead_and_what_it_starts_does_not() {
        std::thread::spawn(|| {
            interactive();
            assert_eq!(priority(), SCREEN);
            let made = std::thread::spawn(|| (class() as u32, priority()));
            let (class, _) = made.join().unwrap();
            assert_eq!(class, libc::qos_class_t::QOS_CLASS_DEFAULT as u32);
            assert_eq!(priority(), SCREEN, "still ahead");
        })
        .join()
        .unwrap();
    }
}
