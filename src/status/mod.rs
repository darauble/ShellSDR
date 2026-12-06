//! The phone status page (spec 49): a read-only page about the running
//! ShellSDR, served over HTTP by a child process (`shellsdr
//! --status-server`, [`child`]) so that a fault in the server cannot stop
//! the receiver (49.9). The application owns the child through
//! [`supervisor::StatusPage`] and hands it, one JSON object per line on its
//! stdin, the settings, a snapshot about once a second, the Report's new
//! events, the spectrum and the theme ([`ToChild`]). The child answers on
//! its stdout with one line per change of its state.

pub mod child;
pub mod http;
pub mod supervisor;

use serde::{Deserialize, Serialize};

/// The status page's default TCP port (the network remote has 7373).
pub const DEFAULT_PORT: u16 = 7374;
/// The default listen address: every interface (a phone is elsewhere).
pub const DEFAULT_LISTEN: &str = "0.0.0.0:7374";

/// One line from the application to the child.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t")]
pub enum ToChild {
    /// First, and again when they change: where to listen, the token, the
    /// Report's folder and profile (older days' logs are read from there),
    /// and the run (a new one tells the phone to start over).
    Settings {
        listen: String,
        token: String,
        report_dir: String,
        profile: String,
        run: String,
    },
    /// The state as it is now (passed through to `/api/snapshot`).
    Snapshot { json: serde_json::Value },
    /// The Report's events since the last ones (numbered by the Report).
    Events { events: Vec<FeedEvent> },
    /// The wideband spectrum, reduced (dB, rounded), for the small
    /// waterfall.
    Spectrum {
        db: Vec<i16>,
        center_hz: f64,
        span_hz: f64,
    },
    /// The running theme's colours (`/api/theme`).
    Theme { json: serde_json::Value },
}

/// One event of the feed: a Report log event with its number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FeedEvent {
    pub seq: u64,
    /// Unix s.
    pub time: i64,
    /// `info`, `warning`, `error`.
    pub level: String,
    /// The Report's category label (`DSC`, `FAX`, ...).
    pub cat: String,
    pub text: String,
    /// A picture it made (served by `/api/picture/<seq>`); other files are
    /// not offered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

/// Whether `path` is a picture the page may show (by its extension).
pub fn is_picture(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|e| p.ends_with(e))
}

/// The listen address with the default port added when none is given.
pub fn with_port(addr: &str) -> String {
    let a = addr.trim();
    if a.is_empty() {
        return DEFAULT_LISTEN.to_string();
    }
    let has_port = match a.rsplit_once(':') {
        Some((h, p)) => p.parse::<u16>().is_ok() && (!h.contains(':') || h.ends_with(']')),
        None => false,
    };
    if has_port {
        a.to_string()
    } else {
        format!("{a}:{DEFAULT_PORT}")
    }
}

/// A new random token: 12 characters a phone keyboard types easily
/// (lower case letters and digits, no look-alikes).
pub fn new_token() -> String {
    const ALPHABET: &[u8] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut bytes = [0u8; 12];
    let from_os = std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .is_ok();
    if !from_os {
        // no /dev/urandom: the standard library's random hash keys
        use std::hash::{BuildHasher, Hasher};
        for (i, b) in bytes.iter_mut().enumerate() {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_usize(i);
            h.write_u128(
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_nanos()),
            );
            *b = h.finish() as u8;
        }
    }
    bytes
        .iter()
        .map(|b| ALPHABET[*b as usize % ALPHABET.len()] as char)
        .collect()
}

/// Whether the listen address reaches beyond this machine.
pub fn beyond_machine(listen: &str) -> bool {
    let host = with_port(listen);
    let host = host.rsplit_once(':').map_or(host.as_str(), |(h, _)| h);
    !matches!(
        host.trim_matches(|c| c == '[' || c == ']'),
        "127.0.0.1" | "localhost" | "::1"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_listen_address_gets_the_default_port() {
        assert_eq!(with_port(""), "0.0.0.0:7374");
        assert_eq!(with_port("192.168.1.5"), "192.168.1.5:7374");
        assert_eq!(with_port("127.0.0.1:8000"), "127.0.0.1:8000");
        assert_eq!(with_port("[::1]:9000"), "[::1]:9000");
        assert!(!beyond_machine("127.0.0.1"));
        assert!(!beyond_machine("[::1]:9000"));
        assert!(beyond_machine("0.0.0.0:7374"));
    }

    #[test]
    fn a_token_is_twelve_easy_characters_and_new_each_time() {
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 12);
        assert!(
            a.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        );
        assert!(!a.contains('l') && !a.contains('0') && !a.contains('1'));
        assert_ne!(a, b);
    }

    #[test]
    fn messages_round_trip_as_one_line() {
        let m = ToChild::Events {
            events: vec![FeedEvent {
                seq: 4,
                time: 1_700_000_000,
                level: "warning".into(),
                cat: "DSC".into(),
                text: "DISTRESS from 277123456".into(),
                file: None,
            }],
        };
        let line = serde_json::to_string(&m).unwrap();
        assert!(!line.contains('\n'));
        assert_eq!(serde_json::from_str::<ToChild>(&line).unwrap(), m);
        assert!(is_picture("/x/DWD_1.PNG") && !is_picture("/x/rec.wav"));
    }
}
