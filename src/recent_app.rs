//! The last few messages of each decoder (0.5.14): the Report's Today page
//! and the status page show them. Read from the decoders' own lists (the
//! day in view), so nothing is kept twice.

use crate::app::AppState;
/// Messages shown per decoder.
pub const RECENT: usize = 5;

/// One message: when (UTC s), where (kHz, 0 when unknown) and a line.
#[derive(Debug, Clone, PartialEq)]
pub struct Recent {
    pub utc: i64,
    pub khz: f64,
    pub text: String,
}

/// The newest `n` of `items` (oldest first in, newest first out).
fn newest<T>(items: impl DoubleEndedIterator<Item = T>, n: usize) -> Vec<T> {
    items.rev().take(n).collect()
}

/// Words joined with single spaces, the empty ones left out.
fn words(parts: &[&str]) -> String {
    parts
        .iter()
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

impl AppState {
    /// The decoders with something heard, each with its newest messages
    /// first: DSC, HFDL, NAVTEX, RTTY, ALE, WSJT.
    pub fn recent(&self) -> Vec<(&'static str, Vec<Recent>)> {
        let mut out = Vec::new();
        let mut put = |cat: &'static str, v: Vec<Recent>| {
            if !v.is_empty() {
                out.push((cat, v));
            }
        };
        if let Some(s) = &self.dsc {
            put(
                "DSC",
                newest(s.view().all().iter(), RECENT)
                    .into_iter()
                    .map(|e| {
                        let r = &e.record;
                        let row = crate::dsc::presentation::list_row(r);
                        let km = if row.km.is_empty() {
                            String::new()
                        } else {
                            format!("{} km", row.km)
                        };
                        Recent {
                            utc: r.utc,
                            khz: 0.0,
                            text: words(&[
                                &row.category,
                                &row.from,
                                "→",
                                &row.to,
                                &row.subject,
                                &km,
                                &row.source,
                            ]),
                        }
                    })
                    .collect(),
            );
        }
        if let Some(s) = &self.hfdl {
            put(
                "HFDL",
                newest(s.entries().iter(), RECENT)
                    .into_iter()
                    .map(|e| {
                        let flight = crate::hfdl::msg::flight(&e.msg.tree).unwrap_or_default();
                        Recent {
                            utc: e.msg.utc as i64,
                            khz: f64::from(e.msg.freq_khz),
                            text: words(&[&flight, &e.subject]),
                        }
                    })
                    .collect(),
            );
        }
        if let Some(s) = &self.navtex {
            put(
                "NAVTEX",
                newest(s.entries().iter(), RECENT)
                    .into_iter()
                    .map(|e| {
                        let r = &e.rec;
                        let st = r.st.as_ref().map_or("", |s| s.name.as_str());
                        let title = r.title.as_deref().unwrap_or("");
                        let subject = if r.b2.is_some() {
                            crate::navtex::record::subject(r.b2)
                        } else {
                            ""
                        };
                        let first = r.text.lines().find(|l| !l.trim().is_empty());
                        Recent {
                            utc: r.utc,
                            khz: r.khz,
                            text: words(&[
                                &r.id,
                                st,
                                subject,
                                if title.is_empty() {
                                    first.unwrap_or("")
                                } else {
                                    title
                                },
                            ]),
                        }
                    })
                    .collect(),
            );
        }
        if let Some(l) = &self.rtty_log {
            put(
                "RTTY",
                newest(0..l.closed(), RECENT)
                    .into_iter()
                    .filter_map(|i| l.row(i))
                    .map(|r| Recent {
                        utc: r.start,
                        khz: r.khz,
                        text: words(&[&r.title, &r.subject]),
                    })
                    .collect(),
            );
        }
        if let Some(s) = &self.ale {
            put(
                "ALE",
                newest(s.entries().iter(), RECENT)
                    .into_iter()
                    .map(|e| {
                        let r = &e.rec;
                        let net = r
                            .from_st
                            .as_ref()
                            .filter(|s| !s.net.is_empty())
                            .map(|s| format!("({})", s.net))
                            .unwrap_or_default();
                        let to = if r.to.is_empty() {
                            String::new()
                        } else {
                            format!("→ {}", r.to.join(","))
                        };
                        Recent {
                            utc: r.utc,
                            khz: r.khz,
                            text: words(&[r.kind.name(), &r.from, &net, &to, &r.amd.join(" ")]),
                        }
                    })
                    .collect(),
            );
        }
        if let Some(s) = &self.wsjt {
            put(
                "WSJT",
                newest(s.recent().iter(), RECENT)
                    .into_iter()
                    .map(|r| {
                        let km = r.km.map(|k| format!("{k:.0} km")).unwrap_or_default();
                        Recent {
                            utc: r.utc,
                            khz: r.dial_hz / 1e3,
                            text: words(&[
                                r.sub.name(),
                                &r.text,
                                &format!("{:+.0} dB", r.snr_db),
                                &km,
                            ]),
                        }
                    })
                    .collect(),
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_comes_first_and_words_skip_the_empty() {
        assert_eq!(
            newest([1, 2, 3, 4, 5, 6, 7].into_iter(), 5),
            [7, 6, 5, 4, 3]
        );
        assert_eq!(
            words(&["SOUND", " PLA ", "", "(HFGCS)"]),
            "SOUND PLA (HFGCS)"
        );
    }

    #[test]
    fn the_last_ale_calls_reach_the_report_and_the_status_page() {
        use crate::ale::call::Kind;
        use crate::ale::service::tests::{UTC, heard, svc};
        let d = std::env::temp_dir().join(format!("shellsdr-recent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let mut s = AppState::with_mock_source();
        assert!(s.recent().is_empty(), "no decoder, nothing");
        let mut a = svc(&d.join("ale"));
        let calls = (0..7)
            .map(|i| heard("PLA", &[], Kind::Sound, 11226.0, UTC + i * 60))
            .chain([heard("SL3ZXB", &["LY2BIS"], Kind::Amd, 14109.0, UTC + 600)])
            .collect();
        a.accept(calls, UTC + 600);
        s.ale = Some(a);
        let r = s.recent();
        assert_eq!(r.len(), 1);
        let (cat, items) = &r[0];
        assert_eq!((*cat, items.len()), ("ALE", RECENT));
        assert_eq!(items[0].utc, UTC + 600, "newest first");
        assert!(
            items[0].text.starts_with("AMD SL3ZXB") && items[0].text.contains("→ LY2BIS QRV 0900"),
            "{}",
            items[0].text
        );
        assert_eq!(items[1].text, "SOUND PLA (HFGCS)");
        assert_eq!(items[1].khz, 11226.0);
        // the phone page's snapshot
        let v = s.status_snapshot();
        assert_eq!(v["recent"][0]["cat"], "ALE");
        assert_eq!(v["recent"][0]["items"].as_array().unwrap().len(), RECENT);
        // the Report's Today page
        s.report_config.dir = d.join("report").to_string_lossy().into_owned();
        s.open_report(std::path::Path::new("/c/ShellSDR/radio.toml"));
        s.open_page(crate::ui::page::WorkOwner::Report);
        let mut t = ratatui::Terminal::new(ratatui::backend::TestBackend::new(140, 60)).unwrap();
        t.draw(|f| crate::ui::render::render(f, &s)).unwrap();
        let screen: String = t
            .backend()
            .buffer()
            .content()
            .chunks(140)
            .map(|r| r.iter().map(|c| c.symbol()).collect::<String>() + "\n")
            .collect();
        assert!(screen.contains("Last heard"), "{screen}");
        assert!(screen.contains("SOUND PLA (HFGCS)"), "{screen}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_last_wsjt_decodes_reach_the_report_and_the_status_page() {
        use crate::wsjt::dials::Sub;
        use crate::wsjt::service::tests::{done, live};
        use crate::wsjt::service::{Prefs, WsjtService};
        let d = std::env::temp_dir().join(format!("shellsdr-recent-wsjt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        let now = 1_800_000_015;
        let mut w = WsjtService::new(
            d.clone(),
            crate::dsc::time::TimeZone::UTC,
            None,
            Prefs::default(),
            now,
        );
        let texts: Vec<String> = (0..6).map(|i| format!("CQ DL{i}ABC JO62")).collect();
        let msgs: Vec<(&str, f32)> = texts.iter().map(|t| (t.as_str(), 0.1)).collect();
        w.accept(&done(Sub::Ft8, now, &msgs), &live(), 0);
        let mut s = AppState::with_mock_source();
        s.wsjt = Some(w);
        let r = s.recent();
        let (cat, items) = &r[0];
        assert_eq!((*cat, items.len()), ("WSJT", RECENT));
        assert_eq!(items[0].text, "FT8 CQ DL5ABC JO62 -10 dB", "newest first");
        assert_eq!(items[0].khz, 14_074.0);
        let v = s.status_snapshot();
        assert_eq!(v["recent"][0]["cat"], "WSJT");
        let _ = std::fs::remove_dir_all(&d);
    }
}
