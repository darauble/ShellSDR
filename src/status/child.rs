//! `shellsdr --status-server` (spec 49.9): the child process that serves
//! the status page. It reads [`ToChild`] lines on stdin, keeps the newest
//! snapshot and the event feed, and serves HTTP; it says what it does on
//! stdout (`listening <addr>`, `error: ...`, `clients <n>`). It limits
//! itself at start and exits when stdin closes.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::http::{Bad, Request, Response, read_request};
use super::{FeedEvent, ToChild, is_picture};

/// The page and its fixed files.
const PAGE: &str = include_str!("page.html");
const MANIFEST: &str = include_str!("manifest.json");
const ICON: &str = include_str!("icon.svg");

/// Events kept for the feed.
pub const MAX_EVENTS: usize = 5000;
/// At most this many connections at once (spec 49.9).
pub const MAX_CONNECTIONS: usize = 16;
/// A request's read and an answer's write time out after this.
const IO_TIMEOUT: Duration = Duration::from_secs(10);
/// Events per answer at most.
const MAX_LIMIT: usize = 1000;
/// The largest picture served.
const MAX_PICTURE_BYTES: u64 = 32 << 20;
/// Thumbnails kept.
const THUMBS: usize = 48;
/// A phone counts as connected for this long after its last request.
const CLIENT_SECS: u64 = 30;
/// The exit code when the address cannot be bound (not retried quickly).
pub const EXIT_BIND: i32 = 3;

/// A thumbnail: (event, width) and its PNG.
type Thumb = ((u64, u32), Arc<Vec<u8>>);

/// What the child serves from.
#[derive(Debug, Default)]
pub struct State {
    pub listen: String,
    pub token: String,
    pub report_dir: String,
    pub profile: String,
    pub run: String,
    pub snapshot: Option<serde_json::Value>,
    pub theme: Option<serde_json::Value>,
    pub events: VecDeque<FeedEvent>,
    pub spectrum: Option<(Vec<i16>, f64, f64)>,
    thumbs: VecDeque<Thumb>,
    clients: HashMap<IpAddr, Instant>,
}

impl State {
    /// Take one line from the application.
    pub fn apply(&mut self, m: ToChild) {
        match m {
            ToChild::Settings {
                listen,
                token,
                report_dir,
                profile,
                run,
            } => {
                if run != self.run {
                    self.events.clear();
                    self.thumbs.clear();
                }
                self.listen = listen;
                self.token = token;
                self.report_dir = report_dir;
                self.profile = profile;
                self.run = run;
            }
            ToChild::Snapshot { json } => self.snapshot = Some(json),
            ToChild::Theme { json } => self.theme = Some(json),
            ToChild::Spectrum {
                db,
                center_hz,
                span_hz,
            } => self.spectrum = Some((db, center_hz, span_hz)),
            ToChild::Events { events } => {
                for e in events {
                    // a resend after a restart of the child: only new ones
                    if self.events.back().is_some_and(|l| l.seq >= e.seq) {
                        continue;
                    }
                    self.events.push_back(e);
                }
                while self.events.len() > MAX_EVENTS {
                    self.events.pop_front();
                }
            }
        }
    }

    fn last_seq(&self) -> u64 {
        self.events.back().map_or(0, |e| e.seq)
    }

    /// Phones seen in the last [`CLIENT_SECS`].
    fn clients(&mut self, now: Instant) -> usize {
        self.clients
            .retain(|_, t| now.duration_since(*t).as_secs() < CLIENT_SECS);
        self.clients.len()
    }
}

fn lock(s: &Mutex<State>) -> MutexGuard<'_, State> {
    s.lock().unwrap_or_else(|e| e.into_inner())
}

/// Two secrets compared in constant time (for equal lengths).
fn same_secret(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// A day as the Report names its log files: `YYYY-MM-DD`, nothing else.
fn valid_day(d: &str) -> bool {
    d.len() == 10
        && d.bytes().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

/// The answer to `req` from `peer`.
pub fn route(state: &Mutex<State>, req: &Request, peer: Option<IpAddr>) -> Response {
    if req.method != "GET" && req.method != "HEAD" {
        return Response::text(405, "only GET");
    }
    let fixed = |ctype, body: &str| {
        let mut r = Response::new(200, ctype, body.as_bytes().to_vec());
        r.cache = ctype != "text/html; charset=utf-8";
        r
    };
    match req.path.as_str() {
        "/" | "/index.html" => return fixed("text/html; charset=utf-8", PAGE),
        "/manifest.json" => return fixed("application/manifest+json", MANIFEST),
        "/icon.svg" => return fixed("image/svg+xml", ICON),
        p if !p.starts_with("/api/") => return Response::text(404, "not found"),
        _ => {}
    }
    let mut s = lock(state);
    if !s.token.is_empty() && !req.token().is_some_and(|t| same_secret(t, &s.token)) {
        return Response::text(401, "token");
    }
    if let Some(ip) = peer {
        s.clients.insert(ip, Instant::now());
    }
    let run = s.run.clone();
    match req.path.as_str() {
        "/api/snapshot" => {
            let mut v = s.snapshot.clone().unwrap_or_else(|| serde_json::json!({}));
            if let Some(o) = v.as_object_mut() {
                o.insert("run".into(), run.into());
                o.insert("seq".into(), s.last_seq().into());
                o.insert("ready".into(), s.snapshot.is_some().into());
            }
            Response::json(v.to_string())
        }
        "/api/events" => {
            let since: u64 = req.param("since").and_then(|v| v.parse().ok()).unwrap_or(0);
            let limit = req
                .param("limit")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(300)
                .clamp(1, MAX_LIMIT);
            let after: Vec<&FeedEvent> = s.events.iter().filter(|e| e.seq > since).collect();
            // From nothing: the newest; catching up: the oldest first.
            let (pick, more) = if since == 0 {
                (&after[after.len().saturating_sub(limit)..], false)
            } else {
                (&after[..after.len().min(limit)], after.len() > limit)
            };
            let body = serde_json::json!({
                "run": run,
                "seq": s.last_seq(),
                "more": more,
                "events": pick,
            });
            Response::json(body.to_string())
        }
        "/api/spectrum" => match &s.spectrum {
            Some((db, c, w)) => Response::json(
                serde_json::json!({"db": db, "center_hz": c, "span_hz": w}).to_string(),
            ),
            None => Response::json("{\"db\":[]}"),
        },
        "/api/theme" => Response::json(
            s.theme
                .clone()
                .unwrap_or_else(|| serde_json::json!({}))
                .to_string(),
        ),
        "/api/log" => {
            let Some(day) = req.param("day").filter(|d| valid_day(d)) else {
                return Response::text(400, "day=YYYY-MM-DD");
            };
            let files = crate::report::store::ReportFiles::new(&s.report_dir, &s.profile);
            drop(s);
            let events: Vec<FeedEvent> = files
                .read_log(day)
                .into_iter()
                .map(|e| FeedEvent {
                    seq: 0,
                    time: e.time,
                    level: level_name(e.level).into(),
                    cat: e.category.label().into(),
                    text: e.text,
                    file: None,
                })
                .collect();
            Response::json(serde_json::json!({"day": day, "events": events}).to_string())
        }
        p => match p
            .strip_prefix("/api/picture/")
            .and_then(|n| n.parse::<u64>().ok())
        {
            Some(seq) => picture(&mut s, seq, req.param("w").and_then(|w| w.parse().ok())),
            None => Response::text(404, "not found"),
        },
    }
}

pub fn level_name(l: crate::report::model::Level) -> &'static str {
    use crate::report::model::Level;
    match l {
        Level::Info => "info",
        Level::Warning => "warning",
        Level::Error => "error",
    }
}

/// A picture of the feed (only a file an event names), scaled down to `w`
/// pixels wide when asked (PNG only).
fn picture(s: &mut MutexGuard<'_, State>, seq: u64, w: Option<u32>) -> Response {
    let Some(file) = s
        .events
        .iter()
        .find(|e| e.seq == seq)
        .and_then(|e| e.file.clone())
        .filter(|f| is_picture(f))
    else {
        return Response::text(404, "no such picture");
    };
    let w = w.map(|w| w.clamp(16, 2048));
    if let Some(w) = w
        && let Some((_, t)) = s.thumbs.iter().find(|(k, _)| *k == (seq, w))
    {
        let mut r = Response::new(200, "image/png", t.as_ref().clone());
        r.cache = true;
        return r;
    }
    let ok_size = std::fs::metadata(&file).is_ok_and(|m| m.len() <= MAX_PICTURE_BYTES);
    if !ok_size {
        return Response::text(404, "picture gone or too large");
    }
    let lower = file.to_ascii_lowercase();
    let ctype = if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else {
        "image/jpeg"
    };
    let scaled = match w {
        Some(w) if ctype == "image/png" => thumbnail(&file, w),
        _ => None,
    };
    let mut r = match scaled {
        Some(png) => {
            let png = Arc::new(png);
            if let Some(w) = w {
                s.thumbs.push_back(((seq, w), Arc::clone(&png)));
                while s.thumbs.len() > THUMBS {
                    s.thumbs.pop_front();
                }
            }
            Response::new(200, "image/png", png.as_ref().clone())
        }
        None => match std::fs::read(&file) {
            Ok(b) => Response::new(200, ctype, b),
            Err(_) => return Response::text(404, "picture unreadable"),
        },
    };
    // a finished picture does not change; a growing one is new in a minute
    r.cache = true;
    r
}

/// A PNG scaled down to `w` pixels wide (box filter); None when it cannot
/// be read or is narrower already.
pub fn thumbnail(path: &str, w: u32) -> Option<Vec<u8>> {
    let mut dec = png::Decoder::new(std::fs::File::open(path).ok()?);
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let (sw, sh) = {
        let i = reader.info();
        (i.width, i.height)
    };
    if u64::from(sw) * u64::from(sh) > 64_000_000 || sw <= w {
        return None;
    }
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let ch = match info.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb | png::ColorType::Indexed => 3,
        png::ColorType::Rgba => 4,
    };
    let (sw, sh) = (info.width as usize, info.height as usize);
    let stride = info.line_size;
    let tw = w as usize;
    let th = (sh * tw / sw).max(1);
    let mut out = vec![0u8; tw * th * ch];
    for ty in 0..th {
        let (y0, y1) = (ty * sh / th, ((ty + 1) * sh / th).max(ty * sh / th + 1));
        for tx in 0..tw {
            let (x0, x1) = (tx * sw / tw, ((tx + 1) * sw / tw).max(tx * sw / tw + 1));
            let n = ((y1 - y0) * (x1 - x0)) as u32;
            for c in 0..ch {
                let mut sum = 0u32;
                for y in y0..y1 {
                    let row = &buf[y * stride..];
                    for x in x0..x1 {
                        sum += u32::from(row[x * ch + c]);
                    }
                }
                out[(ty * tw + tx) * ch + c] = (sum / n) as u8;
            }
        }
    }
    let color = match ch {
        1 => png::ColorType::Grayscale,
        2 => png::ColorType::GrayscaleAlpha,
        3 => png::ColorType::Rgb,
        _ => png::ColorType::Rgba,
    };
    let mut png_out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png_out, tw as u32, th as u32);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().ok()?;
        wr.write_image_data(&out).ok()?;
    }
    Some(png_out)
}

/// One connection: read the request, answer, close.
fn serve(mut stream: TcpStream, state: &Mutex<State>) {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    let peer = stream.peer_addr().ok().map(|a| a.ip());
    let resp = match read_request(&mut stream) {
        Ok(req) => {
            let head = req.method == "HEAD";
            let r = route(state, &req, peer);
            let _ = r.write(&mut stream, head);
            return;
        }
        Err(Bad::TooLarge) => Response::text(413, "too large"),
        Err(Bad::Malformed) => Response::text(400, "bad request"),
        Err(Bad::Closed) => return,
    };
    let _ = resp.write(&mut stream, false);
}

/// Say something to the application (one line).
fn say(line: &str) {
    let out = std::io::stdout();
    let mut o = out.lock();
    let _ = writeln!(o, "{line}");
    let _ = o.flush();
}

/// The child's limits (spec 49.9): lower priority, the first the kernel
/// kills when memory runs out, bounded files and memory, gone with its
/// parent, no file handles inherited.
#[cfg(target_os = "linux")]
fn harden() {
    // file handles the parent's C libraries left open without CLOEXEC
    if let Ok(dir) = std::fs::read_dir("/proc/self/fd") {
        let fds: Vec<i32> = dir
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .filter(|fd| *fd > 2)
            .collect();
        for fd in fds {
            // SAFETY: closing a descriptor number; nothing in this
            // process uses them yet (the directory's own is already shut,
            // which gives EBADF).
            unsafe { libc::close(fd) };
        }
    }
    let _ = std::fs::write("/proc/self/oom_score_adj", "1000");
    // SAFETY: plain system calls on this process with valid arguments.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0);
        let files = libc::rlimit {
            rlim_cur: 64,
            rlim_max: 64,
        };
        libc::setrlimit(libc::RLIMIT_NOFILE, &files);
        #[cfg(target_env = "gnu")]
        libc::mallopt(libc::M_ARENA_MAX, 2);
        #[cfg(target_pointer_width = "64")]
        {
            let mem = libc::rlimit {
                rlim_cur: 2 << 30,
                rlim_max: 2 << 30,
            };
            libc::setrlimit(libc::RLIMIT_AS, &mem);
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn harden() {}

/// The child's main: returns the exit code.
pub fn run() -> i32 {
    harden();
    let state = Arc::new(Mutex::new(State::default()));
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    // the settings come first
    loop {
        match lines.next() {
            Some(Ok(l)) => {
                if let Ok(m) = serde_json::from_str::<ToChild>(&l) {
                    let settings = matches!(m, ToChild::Settings { .. });
                    lock(&state).apply(m);
                    if settings {
                        break;
                    }
                }
            }
            _ => return 0,
        }
    }
    let addr = super::with_port(&lock(&state).listen);
    let listener = match TcpListener::bind(&addr) {
        Ok(l) => l,
        Err(e) => {
            say(&format!("error: cannot listen on {addr}: {e}"));
            return EXIT_BIND;
        }
    };
    say(&format!("listening {addr}"));
    {
        let state = Arc::clone(&state);
        let spawned = std::thread::Builder::new()
            .name("status-accept".into())
            .spawn(move || accept(listener, state));
        if spawned.is_err() {
            say("error: no thread for the listener");
            return 1;
        }
    }
    {
        let state = Arc::clone(&state);
        let _ = std::thread::Builder::new()
            .name("status-clients".into())
            .spawn(move || {
                let mut last = usize::MAX;
                loop {
                    let n = lock(&state).clients(Instant::now());
                    if n != last {
                        say(&format!("clients {n}"));
                        last = n;
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
            });
    }
    for l in lines {
        let Ok(l) = l else { break };
        if let Ok(m) = serde_json::from_str::<ToChild>(&l) {
            lock(&state).apply(m);
        }
    }
    // stdin closed: ShellSDR is gone or switched the page off
    0
}

fn accept(listener: TcpListener, state: Arc<Mutex<State>>) {
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(mut stream) = stream else {
            // e.g. out of file handles: let some close
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
            let _ = Response::text(503, "busy").write(&mut stream, false);
            continue;
        }
        active.fetch_add(1, Ordering::SeqCst);
        let (state, active2) = (Arc::clone(&state), Arc::clone(&active));
        let spawned = std::thread::Builder::new()
            .name("status-conn".into())
            .spawn(move || {
                serve(stream, &state);
                active2.fetch_sub(1, Ordering::SeqCst);
            });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_activity_categories_are_the_reports_labels() {
        let line = PAGE
            .lines()
            .find(|l| l.starts_with("const ACTIVITY = ["))
            .unwrap();
        let labels: Vec<&str> = line.split('"').skip(1).step_by(2).collect();
        assert_eq!(labels.len(), 5, "{line}");
        for l in labels {
            assert!(
                crate::report::model::Category::ALL
                    .iter()
                    .any(|c| c.label() == l),
                "{l} is not a category the app sends"
            );
        }
    }

    fn get(state: &Mutex<State>, target: &str) -> Response {
        let raw = format!("GET {target} HTTP/1.1\r\nHost: x\r\n\r\n");
        let req = read_request(&mut raw.as_bytes()).unwrap();
        route(state, &req, None)
    }

    fn body(r: &Response) -> serde_json::Value {
        serde_json::from_slice(&r.body).unwrap()
    }

    fn ev(seq: u64, file: Option<&str>) -> FeedEvent {
        FeedEvent {
            seq,
            time: 1_700_000_000 + seq as i64,
            level: "info".into(),
            cat: "FAX".into(),
            text: format!("event {seq}"),
            file: file.map(str::to_string),
        }
    }

    fn state(token: &str) -> Mutex<State> {
        let mut s = State::default();
        s.apply(ToChild::Settings {
            listen: "127.0.0.1:0".into(),
            token: token.into(),
            report_dir: "/nonexistent".into(),
            profile: "default".into(),
            run: "r1".into(),
        });
        Mutex::new(s)
    }

    #[test]
    fn the_page_is_open_and_the_data_need_the_token() {
        let s = state("k3y");
        assert_eq!(get(&s, "/").status, 200);
        assert_eq!(get(&s, "/manifest.json").status, 200);
        assert_eq!(get(&s, "/api/snapshot").status, 401);
        assert_eq!(get(&s, "/api/snapshot?token=wrong").status, 401);
        let r = get(&s, "/api/snapshot?token=k3y");
        assert_eq!(r.status, 200);
        assert_eq!(body(&r)["run"], "r1");
        assert_eq!(body(&r)["ready"], false);
        assert_eq!(get(&s, "/etc/passwd").status, 404);
        let no_token = state("");
        assert_eq!(get(&no_token, "/api/snapshot").status, 200, "no token set");
    }

    #[test]
    fn the_feed_gives_the_newest_or_catches_up_in_order() {
        let s = state("");
        lock(&s).apply(ToChild::Events {
            events: (1..=10).map(|i| ev(i, None)).collect(),
        });
        // a resent overlap (a restarted child) is not doubled
        lock(&s).apply(ToChild::Events {
            events: (8..=12).map(|i| ev(i, None)).collect(),
        });
        let seqs = |v: &serde_json::Value| -> Vec<u64> {
            v["events"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["seq"].as_u64().unwrap())
                .collect()
        };
        let b = body(&get(&s, "/api/events?limit=3"));
        assert_eq!(seqs(&b), vec![10, 11, 12], "the newest");
        assert_eq!(b["seq"], 12);
        let b = body(&get(&s, "/api/events?since=4&limit=3"));
        assert_eq!(seqs(&b), vec![5, 6, 7], "the oldest after since");
        assert_eq!(b["more"], true);
        let b = body(&get(&s, "/api/events?since=12"));
        assert!(seqs(&b).is_empty());
        // a new run starts over
        lock(&s).apply(ToChild::Settings {
            listen: String::new(),
            token: String::new(),
            report_dir: String::new(),
            profile: String::new(),
            run: "r2".into(),
        });
        assert_eq!(lock(&s).events.len(), 0);
    }

    #[test]
    fn only_pictures_named_by_an_event_are_served() {
        let dir = std::env::temp_dir().join(format!("shellsdr-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("fax.png");
        {
            let f = std::fs::File::create(&p).unwrap();
            let mut enc = png::Encoder::new(f, 400, 200);
            enc.set_color(png::ColorType::Grayscale);
            let mut w = enc.write_header().unwrap();
            let px: Vec<u8> = (0..400 * 200).map(|i| (i % 400) as u8).collect();
            w.write_image_data(&px).unwrap();
        }
        let wav = dir.join("rec.wav");
        std::fs::write(&wav, b"RIFF").unwrap();
        let s = state("");
        lock(&s).apply(ToChild::Events {
            events: vec![
                ev(1, Some(p.to_str().unwrap())),
                ev(2, Some(wav.to_str().unwrap())),
            ],
        });
        let full = get(&s, "/api/picture/1");
        assert_eq!((full.status, full.content_type), (200, "image/png"));
        let thumb = get(&s, "/api/picture/1?w=100");
        assert_eq!(thumb.status, 200);
        let info = png::Decoder::new(&thumb.body[..]).read_info().unwrap();
        assert_eq!((info.info().width, info.info().height), (100, 50));
        assert_eq!(get(&s, "/api/picture/2").status, 404, "not a picture");
        assert_eq!(get(&s, "/api/picture/3").status, 404, "no such event");
        assert_eq!(get(&s, "/api/log?day=../../etc").status, 400);
        let r = get(&s, "/api/log?day=2026-12-03");
        assert_eq!(body(&r)["events"].as_array().unwrap().len(), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
