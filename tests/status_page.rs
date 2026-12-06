//! The status page's child process (spec 49.9) with the real binary: it
//! serves what it is given, comes back after `kill -9`, and a frozen child
//! never makes the application wait.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use shellsdr::status::FeedEvent;
use shellsdr::status::supervisor::{Config, Phase, StatusPage};

fn free_port() -> u16 {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.local_addr().unwrap().port()
}

fn get(port: u16, path: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: x\r\nAuthorization: Bearer s3cret\r\n\r\n"
    )
    .ok()?;
    let mut out = String::new();
    s.read_to_string(&mut out).ok()?;
    let status = out.get(9..12)?.parse().ok()?;
    let body = out.split_once("\r\n\r\n")?.1.to_string();
    Some((status, body))
}

/// Tick until `ok` holds (at most 10 s).
fn until(page: &mut StatusPage, ok: impl Fn(&StatusPage) -> bool) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_secs(10) {
        page.tick(Instant::now());
        if ok(page) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

fn ev(seq: u64) -> FeedEvent {
    FeedEvent {
        seq,
        time: 1_764_000_000 + seq as i64,
        level: "warning".into(),
        cat: "DSC".into(),
        text: format!("DISTRESS number {seq}"),
        file: None,
    }
}

#[test]
fn the_child_serves_survives_a_kill_and_never_blocks_the_app() {
    let port = free_port();
    let mut page = StatusPage::new(Some(PathBuf::from(env!("CARGO_BIN_EXE_shellsdr"))));
    page.set_config(Some(Config {
        listen: format!("127.0.0.1:{port}"),
        token: "s3cret".into(),
        report_dir: std::env::temp_dir().display().to_string(),
        profile: "none".into(),
    }));
    assert!(
        until(&mut page, |p| matches!(p.phase(), Phase::Listening { .. })),
        "{:?}",
        page.phase()
    );
    page.send_snapshot(serde_json::json!({"now": 5, "host": "test"}));
    page.send_events(vec![ev(1), ev(2)]);
    let served = |port| {
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_secs(5) {
            if let Some((200, b)) = get(port, "/api/events?since=0")
                && b.contains("number 2")
            {
                return true;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    };
    assert!(served(port));
    let (status, body) = get(port, "/api/snapshot").unwrap();
    assert_eq!(status, 200);
    assert!(body.contains("\"host\":\"test\""), "{body}");
    assert_eq!(get(port, "/").unwrap().0, 200);

    // kill -9: it comes back by itself and gets the events again
    let pid = page.child_pid().unwrap();
    unsafe { libc::kill(pid as i32, libc::SIGKILL) };
    assert!(until(&mut page, |p| p
        .child_pid()
        .is_some_and(|n| n != pid)));
    assert!(until(&mut page, |p| matches!(
        p.phase(),
        Phase::Listening { .. }
    )));
    assert_eq!(
        page.sent_seq(),
        0,
        "a new child is sent today's events again"
    );
    page.send_events(vec![ev(1), ev(2)]);
    assert!(served(port));

    // a frozen child: the app's calls return at once
    let pid = page.child_pid().unwrap();
    unsafe { libc::kill(pid as i32, libc::SIGSTOP) };
    let big = serde_json::json!({"pad": "x".repeat(200_000)});
    let t0 = Instant::now();
    for i in 0..200 {
        page.send_snapshot(big.clone());
        page.send_events(vec![ev(10 + i)]);
        page.tick(Instant::now());
    }
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "the app waited {:?}",
        t0.elapsed()
    );
    unsafe { libc::kill(pid as i32, libc::SIGCONT) };

    // off: the child goes, the port closes
    page.set_config(None);
    assert!(!page.running());
    assert!(get(port, "/").is_none());
}
