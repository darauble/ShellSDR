//! The application's side of the status page (spec 49.9): it starts the
//! child, hands it data without ever waiting (a helper thread writes the
//! pipe; a newer snapshot replaces one not yet written), reads its state
//! lines, and starts it again when it ends (1 s, 2 s, 4 s ... 60 s; five
//! failures in ten minutes leave it stopped).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, unbounded};

use super::{FeedEvent, ToChild};

/// Events waiting for the pipe at most (the oldest go first).
const MAX_PENDING_EVENTS: usize = 6000;
/// Failures within [`FAIL_WINDOW`] that stop the restarts.
const MAX_FAILURES: usize = 5;
const FAIL_WINDOW: Duration = Duration::from_secs(600);
/// A bind error is tried again after this.
const BIND_RETRY: Duration = Duration::from_secs(60);

/// What the child is to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub listen: String,
    pub token: String,
    pub report_dir: String,
    pub profile: String,
}

/// The state shown in the Report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Off,
    Starting,
    Listening {
        addr: String,
        clients: usize,
    },
    /// It ended or could not bind; tried again at the time shown.
    Retrying(String),
    /// Too many failures: stopped until switched Off and On.
    Stopped(String),
}

/// What waits for the pipe.
#[derive(Default)]
struct Pending {
    lines: VecDeque<String>,
    snapshot: Option<String>,
    spectrum: Option<String>,
    closed: bool,
}

struct Outbox {
    m: Mutex<Pending>,
    cv: Condvar,
}

impl Outbox {
    fn with(&self, f: impl FnOnce(&mut Pending)) {
        let mut p = self.m.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut p);
        self.cv.notify_one();
    }
}

struct Running {
    child: Child,
    outbox: Arc<Outbox>,
    lines: Receiver<String>,
    config: Config,
    bind_error: bool,
}

/// The status page's server, as the application sees it.
pub struct StatusPage {
    /// The executable to start (None: not possible, e.g. in unit tests).
    exe: Option<PathBuf>,
    run: String,
    want: Option<Config>,
    child: Option<Running>,
    failures: VecDeque<Instant>,
    next_try: Option<Instant>,
    phase: Phase,
    /// The last event number handed over.
    sent_seq: u64,
    theme_sent: Option<String>,
    /// For the Report's log (taken by the application).
    log: Vec<(bool, String)>,
}

impl Default for StatusPage {
    fn default() -> Self {
        Self::new(default_exe())
    }
}

/// This program (`ps` then shows the child as `shellsdr`); when its file
/// was replaced or removed by an upgrade, `/proc/self/exe` on Linux still
/// starts the running one. None in unit tests, whose executable is the
/// test runner.
fn default_exe() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    match std::env::current_exe() {
        Ok(p) if p.exists() => Some(p),
        _ if cfg!(target_os = "linux") => Some(PathBuf::from("/proc/self/exe")),
        _ => None,
    }
}

impl std::fmt::Debug for StatusPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StatusPage")
            .field("phase", &self.phase)
            .field("running", &self.child.is_some())
            .field("sent_seq", &self.sent_seq)
            .finish()
    }
}

impl Drop for StatusPage {
    fn drop(&mut self) {
        self.stop_child();
    }
}

impl StatusPage {
    pub fn new(exe: Option<PathBuf>) -> Self {
        let pid = std::process::id();
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        Self {
            exe,
            run: format!("{t:x}-{pid:x}"),
            want: None,
            child: None,
            failures: VecDeque::new(),
            next_try: None,
            phase: Phase::Off,
            sent_seq: 0,
            theme_sent: None,
            log: Vec::new(),
        }
    }

    pub fn phase(&self) -> &Phase {
        &self.phase
    }

    /// The run: changes when ShellSDR starts again (the phone starts over).
    pub fn run_id(&self) -> &str {
        &self.run
    }

    /// Switch it on (with these settings) or off.
    pub fn set_config(&mut self, want: Option<Config>) {
        if want.is_none() && self.want.is_some() {
            self.stop_child();
            self.failures.clear();
            self.next_try = None;
            self.phase = Phase::Off;
            self.log.push((false, "Status page off".into()));
        }
        if want.is_some() && self.want.is_none() {
            // switched On again: a stop after failures is forgotten
            self.failures.clear();
            self.next_try = None;
            if matches!(self.phase, Phase::Off | Phase::Stopped(_)) {
                self.phase = Phase::Starting;
            }
        }
        self.want = want;
    }

    /// The child's process id (tests, diagnostics).
    pub fn child_pid(&self) -> Option<u32> {
        self.child.as_ref().map(|r| r.child.id())
    }

    /// Whether the child runs and takes data.
    pub fn running(&self) -> bool {
        self.child.is_some()
    }

    /// The last event number handed to the child (0 after a start: send
    /// today's again).
    pub fn sent_seq(&self) -> u64 {
        self.sent_seq
    }

    /// Lines for the Report: (a problem, the text).
    pub fn take_log(&mut self) -> Vec<(bool, String)> {
        std::mem::take(&mut self.log)
    }

    /// About once a second: follow the child, start it when due.
    pub fn tick(&mut self, now: Instant) {
        let Some(want) = self.want.clone() else {
            return;
        };
        if let Some(r) = &self.child
            && r.config.listen != want.listen
        {
            // another address: a new child binds it
            self.stop_child();
            self.next_try = None;
        }
        if let Some(r) = &mut self.child
            && r.config != want
        {
            r.config = want.clone();
            let line = settings_line(&want, &self.run);
            r.outbox.with(|p| p.lines.push_back(line));
        }
        self.follow(now);
        if self.child.is_none()
            && !matches!(self.phase, Phase::Stopped(_))
            && self.next_try.is_none_or(|t| now >= t)
        {
            self.start(&want, now);
        }
    }

    /// Read the child's lines; notice its end.
    fn follow(&mut self, now: Instant) {
        let Some(r) = &mut self.child else {
            return;
        };
        while let Ok(l) = r.lines.try_recv() {
            if let Some(addr) = l.strip_prefix("listening ") {
                let first = !matches!(self.phase, Phase::Listening { .. });
                self.phase = Phase::Listening {
                    addr: addr.to_string(),
                    clients: 0,
                };
                if first {
                    self.log
                        .push((false, format!("Status page listening on {addr}")));
                }
            } else if let Some(n) = l.strip_prefix("clients ") {
                if let Phase::Listening { clients, .. } = &mut self.phase {
                    *clients = n.trim().parse().unwrap_or(0);
                }
            } else if let Some(e) = l.strip_prefix("error: ") {
                r.bind_error = e.starts_with("cannot listen");
                self.phase = Phase::Retrying(e.to_string());
            }
        }
        let status = match r.child.try_wait() {
            Ok(None) => return,
            Ok(Some(s)) => s,
            Err(e) => {
                self.log.push((true, format!("Status page: {e}")));
                return;
            }
        };
        let bind = r.bind_error || status.code() == Some(super::child::EXIT_BIND);
        let why = match &self.phase {
            Phase::Retrying(e) => e.clone(),
            _ => format!("the server ended ({status})"),
        };
        self.child = None;
        if bind {
            self.next_try = Some(now + BIND_RETRY);
            self.phase = Phase::Retrying(why.clone());
            self.log
                .push((true, format!("Status page: {why}; trying again in 60 s")));
            return;
        }
        self.failure(now, why);
    }

    /// The child failed: start it again later, or stop after too many.
    fn failure(&mut self, now: Instant, why: String) {
        self.failures.push_back(now);
        while self
            .failures
            .front()
            .is_some_and(|t| now.duration_since(*t) > FAIL_WINDOW)
        {
            self.failures.pop_front();
        }
        let n = self.failures.len();
        if n >= MAX_FAILURES {
            self.phase = Phase::Stopped(why.clone());
            self.log.push((
                true,
                format!("Status page stopped after {n} failures: {why}"),
            ));
            return;
        }
        let delay = Duration::from_secs((1u64 << (n - 1).min(6)).min(60));
        self.next_try = Some(now + delay);
        self.phase = Phase::Retrying(why.clone());
        self.log.push((
            true,
            format!(
                "Status page server failed ({why}); starting again in {} s",
                delay.as_secs()
            ),
        ));
    }

    fn start(&mut self, want: &Config, now: Instant) {
        let Some(exe) = self.exe.clone() else {
            self.phase = Phase::Stopped("cannot start the server here".into());
            return;
        };
        let spawned = Command::new(&exe)
            .arg("--status-server")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                self.failure(now, format!("cannot start {}: {e}", exe.display()));
                return;
            }
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            self.failure(now, "no pipes to the server".into());
            return;
        };
        let outbox = Arc::new(Outbox {
            m: Mutex::new(Pending::default()),
            cv: Condvar::new(),
        });
        let line = settings_line(want, &self.run);
        outbox.with(|p| p.lines.push_back(line));
        let ob = Arc::clone(&outbox);
        let writer = std::thread::Builder::new()
            .name("status-pipe".into())
            .spawn(move || write_loop(stdin, &ob));
        let (tx, rx) = unbounded();
        let reader = std::thread::Builder::new()
            .name("status-read".into())
            .spawn(move || {
                for l in BufReader::new(stdout).lines() {
                    let Ok(l) = l else { break };
                    if tx.send(l).is_err() {
                        break;
                    }
                }
            });
        if writer.is_err() || reader.is_err() {
            outbox.with(|p| p.closed = true);
            let _ = child.kill();
            let _ = child.wait();
            self.failure(now, "no thread for the pipes".into());
            return;
        }
        self.child = Some(Running {
            child,
            outbox,
            lines: rx,
            config: want.clone(),
            bind_error: false,
        });
        self.sent_seq = 0;
        self.theme_sent = None;
        if !matches!(self.phase, Phase::Listening { .. }) {
            self.phase = Phase::Starting;
        }
    }

    fn stop_child(&mut self) {
        if let Some(mut r) = self.child.take() {
            r.outbox.with(|p| p.closed = true);
            let _ = r.child.kill();
            let _ = r.child.wait();
        }
    }

    fn send(&self, f: impl FnOnce(&mut Pending)) {
        if let Some(r) = &self.child {
            r.outbox.with(f);
        }
    }

    /// The state now (replaces one not yet written).
    pub fn send_snapshot(&self, json: serde_json::Value) {
        let line = line(&ToChild::Snapshot { json });
        self.send(|p| p.snapshot = Some(line));
    }

    pub fn send_spectrum(&self, db: Vec<i16>, center_hz: f64, span_hz: f64) {
        let line = line(&ToChild::Spectrum {
            db,
            center_hz,
            span_hz,
        });
        self.send(|p| p.spectrum = Some(line));
    }

    /// New events (numbered; the last one's number is remembered).
    pub fn send_events(&mut self, events: Vec<FeedEvent>) {
        let Some(last) = events.last().map(|e| e.seq) else {
            return;
        };
        if self.child.is_none() {
            return;
        }
        self.sent_seq = last;
        let line = line(&ToChild::Events { events });
        self.send(|p| {
            p.lines.push_back(line);
            while p.lines.len() > MAX_PENDING_EVENTS {
                p.lines.pop_front();
            }
        });
    }

    /// The theme, when it differs from the one sent.
    pub fn send_theme(&mut self, json: serde_json::Value) {
        let s = json.to_string();
        if self.child.is_none() || self.theme_sent.as_deref() == Some(s.as_str()) {
            return;
        }
        self.theme_sent = Some(s);
        let line = line(&ToChild::Theme { json });
        self.send(|p| p.lines.push_back(line));
    }
}

fn line(m: &ToChild) -> String {
    serde_json::to_string(m).unwrap_or_default()
}

fn settings_line(c: &Config, run: &str) -> String {
    line(&ToChild::Settings {
        listen: c.listen.clone(),
        token: c.token.clone(),
        report_dir: c.report_dir.clone(),
        profile: c.profile.clone(),
        run: run.to_string(),
    })
}

/// The helper thread: write what waits, in order (settings and events,
/// then the newest snapshot and spectrum); end when closed or the pipe
/// fails (the child is gone).
fn write_loop(mut stdin: ChildStdin, ob: &Outbox) {
    loop {
        let (lines, snapshot, spectrum, closed) = {
            let mut p = ob.m.lock().unwrap_or_else(|e| e.into_inner());
            while p.lines.is_empty() && p.snapshot.is_none() && p.spectrum.is_none() && !p.closed {
                p = ob.cv.wait(p).unwrap_or_else(|e| e.into_inner());
            }
            (
                std::mem::take(&mut p.lines),
                p.snapshot.take(),
                p.spectrum.take(),
                p.closed,
            )
        };
        if closed {
            return;
        }
        let mut out = String::new();
        for l in lines.into_iter().chain(snapshot).chain(spectrum) {
            out.push_str(&l);
            out.push('\n');
        }
        if stdin.write_all(out.as_bytes()).is_err() || stdin.flush().is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config {
            listen: "127.0.0.1:0".into(),
            token: "t".into(),
            report_dir: "/tmp".into(),
            profile: "p".into(),
        }
    }

    #[test]
    fn without_an_executable_it_says_so_and_does_not_retry() {
        let mut s = StatusPage::new(None);
        assert_eq!(s.phase(), &Phase::Off);
        s.set_config(Some(cfg()));
        s.tick(Instant::now());
        assert!(matches!(s.phase(), Phase::Stopped(_)));
        assert!(!s.running());
        s.set_config(None);
        assert_eq!(s.phase(), &Phase::Off);
    }

    #[test]
    fn failures_back_off_then_stop() {
        let mut s = StatusPage::new(Some(PathBuf::from("/nonexistent/shellsdr")));
        s.set_config(Some(cfg()));
        let t0 = Instant::now();
        s.tick(t0);
        assert!(matches!(s.phase(), Phase::Retrying(_)), "{:?}", s.phase());
        assert_eq!(s.next_try, Some(t0 + Duration::from_secs(1)));
        s.tick(t0 + Duration::from_millis(500));
        assert_eq!(s.failures.len(), 1, "not before its time");
        let mut t = t0;
        for want in [2, 4, 8] {
            t = s.next_try.unwrap();
            s.tick(t);
            assert_eq!(s.next_try, Some(t + Duration::from_secs(want)));
        }
        s.tick(s.next_try.unwrap());
        assert!(matches!(s.phase(), Phase::Stopped(_)));
        assert!(s.take_log().iter().all(|(problem, _)| *problem));
        // Off and On again: tried at once
        s.set_config(None);
        s.set_config(Some(cfg()));
        s.tick(t + Duration::from_secs(100));
        assert_eq!(s.failures.len(), 1);
    }
}
