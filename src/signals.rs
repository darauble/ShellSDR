//! Quitting on a signal (DSQrust 0.5.20, ShellSDR 0.6.38-b): SIGTERM (a
//! plain `kill`, the session ending), SIGINT (Ctrl+C in the terminal it was
//! started from) and SIGHUP (that terminal closed) ask the program to quit
//! as the user would, so what the receivers have open is closed and written
//! first. A second signal while it quits ends it at once. SIGKILL and a
//! crash cannot be caught: the live text kept on disk
//! (`navtex::held`) is taken in at the next start.

use std::sync::atomic::{AtomicU32, Ordering};

/// The signals received (counted, so a second one ends the program).
static RECEIVED: AtomicU32 = AtomicU32::new(0);

extern "C" fn on_signal(_: libc::c_int) {
    // only an atomic store and, the second time, _exit: both safe here
    if RECEIVED.fetch_add(1, Ordering::SeqCst) >= 1 {
        unsafe { libc::_exit(130) };
    }
}

/// The signals caught; Windows (the client) has no SIGHUP.
#[cfg(unix)]
const SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGINT, libc::SIGHUP];
#[cfg(not(unix))]
const SIGNALS: [libc::c_int; 2] = [libc::SIGTERM, libc::SIGINT];

/// Catch SIGTERM, SIGINT and SIGHUP (not on Windows).
pub fn install() {
    for s in SIGNALS {
        // SAFETY: the handler only touches an atomic and calls _exit.
        unsafe {
            libc::signal(s, on_signal as *const () as libc::sighandler_t);
        }
    }
}

/// Whether a signal asked the program to quit.
pub fn quit_asked() -> bool {
    RECEIVED.load(Ordering::SeqCst) > 0
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_signal_asks_to_quit() {
        super::install();
        assert!(!super::quit_asked());
        unsafe { libc::raise(libc::SIGHUP) };
        assert!(super::quit_asked());
        // put the counter back for other tests in this process
        super::RECEIVED.store(0, std::sync::atomic::Ordering::SeqCst);
    }
}
