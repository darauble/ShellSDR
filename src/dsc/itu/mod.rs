//! Coast stations from the ITU's maritime database (MARS,
//! `https://mmsapp.itu.int/mmsapp`): the heard coast MMSIs are looked up
//! one by one and cached for good in `<message dir>/stations/itu_stations.csv`
//! (SPECIFICATION.md 69).
//!
//! MARS is a web form, not a download: a search by MMSI (a POST) lists the
//! stations that share it, and each station's page (a GET) has its
//! position. Its firewall refuses more than a few POSTs a minute, so the
//! searches are spaced (`SEARCH_GAP`).

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// MARS's application.
pub const BASE_URL: &str = "https://mmsapp.itu.int/mmsapp";
/// The least time between two searches (POSTs): MARS's firewall refused a
/// few more than three a minute (2026-12-14).
pub const SEARCH_GAP: Duration = Duration::from_secs(20);
/// The least time between two station pages (GETs).
const STATION_GAP: Duration = Duration::from_secs(2);
/// How long to wait when the firewall refuses (HTTP 403), and how many
/// times to ask before giving up.
const REFUSED_WAIT: Duration = Duration::from_secs(120);
const REFUSED_TRIES: u32 = 3;
const TIMEOUT: Duration = Duration::from_secs(30);

/// MARS on the network. `cancel` stops it between requests and in its
/// waits.
pub struct Web {
    agent: ureq::Agent,
    cancel: Arc<AtomicBool>,
    last_search: Option<Instant>,
    last_station: Option<Instant>,
}

impl Web {
    pub fn new(cancel: Arc<AtomicBool>) -> Web {
        Web {
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(TIMEOUT))
                .http_status_as_error(false)
                .user_agent("shellsdr")
                .build()
                .into(),
            cancel,
            last_search: None,
            last_station: None,
        }
    }

    /// Sleep until `gap` after `since`, in short steps so a stop is quick.
    fn wait(&self, since: Option<Instant>, gap: Duration) -> Result<(), String> {
        let Some(since) = since else { return Ok(()) };
        while since.elapsed() < gap {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("stopped".into());
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    /// One request, asked again after a wait when the firewall refuses.
    fn ask(
        &self,
        what: &str,
        send: impl Fn(&ureq::Agent) -> Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<String, String> {
        for attempt in 1..=REFUSED_TRIES {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("stopped".into());
            }
            let mut resp = send(&self.agent).map_err(|e| format!("{what}: {e}"))?;
            let status = resp.status().as_u16();
            if status == 403 {
                if attempt < REFUSED_TRIES {
                    self.wait(Some(Instant::now()), REFUSED_WAIT)?;
                }
                continue;
            }
            if status != 200 {
                return Err(format!("{what}: HTTP {status}"));
            }
            return resp
                .body_mut()
                .with_config()
                .limit(8 << 20)
                .read_to_string()
                .map_err(|e| format!("{what}: {e}"));
        }
        Err(format!(
            "{what}: MARS refused the requests (HTTP 403) {REFUSED_TRIES} times"
        ))
    }
}

impl Mars for Web {
    fn search(&mut self, mmsi: &str) -> Result<String, String> {
        self.wait(self.last_search, SEARCH_GAP)?;
        let url = format!("{BASE_URL}/CoastStation/list");
        let r = self.ask("search", |a| {
            a.post(&url).send_form([
                ("viewCommand", "Search"),
                ("Search.MaritimeMobileServiceIdentity", mmsi),
            ])
        });
        self.last_search = Some(Instant::now());
        r
    }

    fn station(&mut self, id: u32) -> Result<String, String> {
        self.wait(self.last_station, STATION_GAP)?;
        let url = format!("{BASE_URL}/coaststation/one/{id}");
        let r = self.ask("station page", |a| a.get(&url).call());
        self.last_station = Some(Instant::now());
        r
    }
}

/// `update_with` on the network.
pub fn update(
    dir: &Path,
    now: i64,
    cancel: Arc<AtomicBool>,
    progress: &mut dyn FnMut(usize, usize),
) -> Summary {
    let mut web = Web::new(cancel.clone());
    update_with(dir, &mut web, now, &cancel, progress)
}

/// The two requests MARS answers (the real one is `Web`).
pub trait Mars {
    /// The search answer for an MMSI.
    fn search(&mut self, mmsi: &str) -> Result<String, String>;
    /// A station's page.
    fn station(&mut self, id: u32) -> Result<String, String>;
}

/// What MARS has for an MMSI: nothing (`default`), or the names of the
/// stations sharing it and a position when one of them has it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub name: Option<String>,
    pub position: Option<(f64, f64)>,
}

/// Look up one MMSI.
pub fn look_up(mars: &mut impl Mars, mmsi: &str) -> Result<Found, String> {
    let listed: Vec<Listed> = parse_search(&mars.search(mmsi)?)?
        .into_iter()
        .filter(|l| l.mmsi == mmsi)
        .collect();
    if listed.is_empty() {
        return Ok(Found::default());
    }
    let mut names: Vec<&str> = Vec::new();
    for l in &listed {
        if !l.name.is_empty() && !names.contains(&l.name.as_str()) {
            names.push(&l.name);
        }
    }
    // The stations that keep a DSC watch first: they are the ones calling.
    let mut order: Vec<&Listed> = listed.iter().collect();
    order.sort_by_key(|l| !l.services.contains("DSC-WATCH"));
    let mut position = None;
    for l in order {
        position = parse_station(&mars.station(l.id)?);
        if position.is_some() {
            break;
        }
    }
    Ok(Found {
        name: (!names.is_empty()).then(|| names.join(" / ")),
        position,
    })
}

/// What an update did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    /// Heard coast MMSIs not cached yet.
    pub total: usize,
    /// Of those, looked up (and cached).
    pub done: usize,
    /// Of those, in MARS.
    pub found: usize,
    /// Of those, with a position.
    pub positioned: usize,
    /// Why it stopped before the end.
    pub failure: Option<String>,
}

/// Look up the coast stations heard in `dir`'s day files that the cache
/// does not have, appending each to it as it comes. `progress` hears
/// `(done, total)`. Blocks; call it on a thread.
pub fn update_with(
    dir: &Path,
    mars: &mut impl Mars,
    now: i64,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(usize, usize),
) -> Summary {
    let cache = dir.join("stations").join(crate::dsc::stations::ITU_FILE);
    let cached: BTreeSet<String> = std::fs::read_to_string(&cache)
        .map(|t| {
            crate::dsc::csv::parse(&t)
                .into_iter()
                .skip(1)
                .filter_map(|row| row.into_iter().next())
                .map(|m| m.trim().to_string())
                .collect()
        })
        .unwrap_or_default();
    let todo: Vec<String> = heard_coast_stations(dir)
        .into_iter()
        .filter(|m| !cached.contains(m))
        .collect();
    let mut s = Summary {
        total: todo.len(),
        ..Summary::default()
    };
    progress(0, s.total);
    for mmsi in todo {
        if cancel.load(Ordering::Relaxed) {
            s.failure = Some("stopped".into());
            break;
        }
        let f = match look_up(mars, &mmsi) {
            Ok(f) => f,
            Err(e) => {
                s.failure = Some(format!("{mmsi}: {e}"));
                break;
            }
        };
        if let Err(e) = crate::dsc::stations::append_line(&cache, &row(&mmsi, &f, now)) {
            s.failure = Some(e);
            break;
        }
        s.done += 1;
        s.found += usize::from(f.name.is_some());
        s.positioned += usize::from(f.position.is_some());
        progress(s.done, s.total);
    }
    s
}

/// The coast stations (`00` MMSIs) that called in `dir`'s day files, with
/// a good ECC (a garbled MMSI is not looked up).
fn heard_coast_stations(dir: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return out;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "ndjson") {
            continue;
        }
        for r in crate::dsc::store::dayfile::read(&path) {
            if let Some(from) = r.message.from.filter(|_| r.message.ecc.ok)
                && from.digits.len() == 9
                && from.digits.starts_with("00")
            {
                out.insert(from.digits);
            }
        }
    }
    out
}

/// The cache line of a looked-up MMSI (the position cache's columns).
fn row(mmsi: &str, f: &Found, now: i64) -> String {
    let country = crate::dsc::domain::identity::classify(mmsi)
        .mid
        .and_then(crate::dsc::domain::mid::administrations)
        .unwrap_or_default();
    let (lat, lon) = f
        .position
        .map(|(a, o)| (format!("{a:.6}"), format!("{o:.6}")))
        .unwrap_or_default();
    format!(
        "{mmsi},{},,{},coast,{lat},{lon},itu,{now}\n",
        csv_field(f.name.as_deref().unwrap_or_default()),
        csv_field(&country)
    )
}

/// A CSV field, quoted when it must be.
fn csv_field(v: &str) -> String {
    let v = v.replace(['\n', '\r'], " ");
    if v.contains([',', '"']) {
        format!("\"{}\"", v.replace('"', "\"\""))
    } else {
        v
    }
}

/// A station in a MARS search answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    /// MARS's own number of the station (its page is `one/<id>`).
    pub id: u32,
    pub name: String,
    pub mmsi: String,
    /// The services column, as `DSC-WATCH, MED-ADVICE, CP`.
    pub services: String,
}

/// The stations of a search answer; an error when the page is not one.
pub fn parse_search(html: &str) -> Result<Vec<Listed>, String> {
    let body = html
        .find("Coast Station List")
        .and_then(|i| between(&html[i..], "<tbody>", "</tbody>"))
        .ok_or("not a MARS search answer")?;
    let mut out = Vec::new();
    for row in body.split("<tr").skip(1) {
        let Some(id) = between(row, "name=\"onview\" value=\"", "\"").and_then(|v| v.parse().ok())
        else {
            continue;
        };
        let cells = cells(row);
        let (Some(name), Some(mmsi)) = (cells.get(1), cells.get(3)) else {
            continue;
        };
        out.push(Listed {
            id,
            name: name.clone(),
            mmsi: mmsi.clone(),
            services: cells.get(4).cloned().unwrap_or_default(),
        });
    }
    Ok(out)
}

/// The position on a station's page, degrees (north and east positive);
/// `None` when MARS has none.
pub fn parse_station(html: &str) -> Option<(f64, f64)> {
    let lat = between(html, "<div>Latitude</div>", "<div>Longitude</div>")?;
    let rest = &html[html.find("<div>Longitude</div>")?..];
    let lon = between(rest, "<div>Longitude</div>", "<div>MMSI</div>")?;
    let lat = degrees(&labels(lat), 'N', 'S', 90.0)?;
    let lon = degrees(&labels(lon), 'E', 'W', 180.0)?;
    Some((lat, lon))
}

/// Degrees, minutes, seconds and the hemisphere (as `43 27 10 N`).
fn degrees(v: &[String], plus: char, minus: char, max: f64) -> Option<f64> {
    let [d, m, s, h] = v else { return None };
    let num = |t: &str| -> Option<f64> {
        if t.is_empty() {
            Some(0.0)
        } else {
            t.parse().ok()
        }
    };
    let d: f64 = d.parse().ok()?;
    let value = d + num(m)? / 60.0 + num(s)? / 3600.0;
    let sign = match h.chars().next()? {
        c if c == plus => 1.0,
        c if c == minus => -1.0,
        _ => return None,
    };
    (value <= max).then_some(sign * value)
}

/// The text between the first `start` and the `end` after it.
fn between<'a>(s: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let i = s.find(start)? + start.len();
    let j = s[i..].find(end)?;
    Some(&s[i..i + j])
}

/// The texts of the `<label>`s in `s`.
fn labels(s: &str) -> Vec<String> {
    elements(s, "<label", "</label>")
}

/// The texts of the `<td>`s in a table row.
fn cells(row: &str) -> Vec<String> {
    elements(row, "<td", "</td>")
}

fn elements(s: &str, open: &str, close: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = s;
    while let Some(i) = rest.find(open) {
        let after = &rest[i..];
        let (Some(gt), Some(end)) = (after.find('>'), after.find(close)) else {
            break;
        };
        out.push(text(after.get(gt + 1..end).unwrap_or_default()));
        rest = &after[end + close.len()..];
    }
    out
}

/// The text of an HTML fragment: tags dropped, entities read, white space
/// collapsed.
fn text(html: &str) -> String {
    let mut plain = String::new();
    let mut in_tag = false;
    for c in html.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => {
                in_tag = false;
                plain.push(' ');
            }
            _ if !in_tag => plain.push(c),
            _ => {}
        }
    }
    unescape(&plain)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let entity = rest[1..].find(';').map(|j| &rest[1..1 + j]);
        let ch = entity.and_then(|e| match e {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ => {
                let n = e.strip_prefix('#')?;
                let code = match n.strip_prefix(['x', 'X']) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                    None => n.parse().ok()?,
                };
                char::from_u32(code)
            }
        });
        match (ch, entity) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e.len() + 2..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// MARS from the saved pages, for tests: `002241022` has its five
/// stations, anything else none; station 1029 has Coruna's page, the
/// others Sabang's (no position). Every request is noted.
#[cfg(test)]
pub(crate) mod fake {
    use super::Mars;

    #[derive(Default)]
    pub struct Fake {
        pub asked: Vec<String>,
        pub fail_search: Option<&'static str>,
    }

    impl Mars for Fake {
        fn search(&mut self, mmsi: &str) -> Result<String, String> {
            self.asked.push(format!("search {mmsi}"));
            if let Some(e) = self.fail_search {
                return Err(e.into());
            }
            Ok(match mmsi {
                "002241022" => include_str!("testdata/search_002241022.html"),
                _ => include_str!("testdata/search_none.html"),
            }
            .into())
        }
        fn station(&mut self, id: u32) -> Result<String, String> {
            self.asked.push(format!("station {id}"));
            Ok(match id {
                1029 => include_str!("testdata/station_coruna.html"),
                _ => include_str!("testdata/station_sabang.html"),
            }
            .into())
        }
    }

    /// The saved day file: 002241022 and 002570000 call, a ship calls, and
    /// 002371000 calls with a bad ECC.
    pub const HEARD: &str = include_str!("testdata/heard.ndjson");
}

#[cfg(test)]
mod tests {
    use super::fake::{Fake, HEARD};
    use super::*;
    use std::path::PathBuf;

    fn message_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("shellsdr-itu-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("2026-11-14.ndjson"), HEARD).unwrap();
        d
    }

    #[test]
    fn a_shared_mmsi_joins_the_names_and_takes_the_first_dsc_watch_position() {
        let mut mars = Fake::default();
        let f = look_up(&mut mars, "002241022").unwrap();
        assert_eq!(
            f.name.as_deref(),
            Some("CORUNA RADIO / FINISTERRE RADIO / MACHICHACO RADIO / MADRID RADIO / RCC CORUNA")
        );
        let (lat, lon) = f.position.unwrap();
        assert!((lat - 43.452_778).abs() < 1e-6 && (lon + 8.283_333).abs() < 1e-6);
        // Coruna Radio (273) has no position in the fake: Finisterre's
        // page (1029) is next, and the search stops there.
        assert_eq!(
            mars.asked,
            ["search 002241022", "station 273", "station 1029"]
        );
        let none = look_up(&mut mars, "002570000").unwrap();
        assert_eq!(none, Found::default());
    }

    #[test]
    fn the_update_looks_up_heard_coast_stations_once_and_caches_them_for_good() {
        let d = message_dir("update");
        let cancel = AtomicBool::new(false);
        let mut seen = Vec::new();
        let mut mars = Fake::default();
        let s = update_with(&d, &mut mars, 1_797_000_000, &cancel, &mut |n, of| {
            seen.push((n, of))
        });
        // Heard: 002241022 and 002570000 (a ship and a call with a bad
        // ECC from 002371000 are not).
        assert_eq!(
            s,
            Summary {
                total: 2,
                done: 2,
                found: 1,
                positioned: 1,
                failure: None,
            }
        );
        assert_eq!(seen, [(0, 2), (1, 2), (2, 2)]);
        assert_eq!(
            std::fs::read_to_string(d.join("stations/itu_stations.csv")).unwrap(),
            "mmsi,name,callsign,country,type,lat,lon,pos_source,pos_time\n\
             002241022,CORUNA RADIO / FINISTERRE RADIO / MACHICHACO RADIO / MADRID RADIO / RCC CORUNA,,Spain,coast,43.452778,-8.283333,itu,1797000000\n\
             002570000,,,Norway,coast,,,itu,1797000000\n"
        );
        // Again: nothing is asked, found or not.
        let mut again = Fake::default();
        let s = update_with(&d, &mut again, 1_797_100_000, &cancel, &mut |_, _| {});
        assert_eq!(s.total, 0);
        assert!(again.asked.is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_refused_update_keeps_what_it_had_and_says_why() {
        let d = message_dir("refused");
        let cancel = AtomicBool::new(false);
        let mut mars = Fake {
            fail_search: Some("HTTP 403"),
            ..Fake::default()
        };
        let s = update_with(&d, &mut mars, 1_797_000_000, &cancel, &mut |_, _| {});
        assert_eq!((s.total, s.done), (2, 0));
        assert_eq!(s.failure.as_deref(), Some("002241022: HTTP 403"));
        assert!(!d.join("stations/itu_stations.csv").exists());
        // Stopped before it starts: nothing asked.
        cancel.store(true, Ordering::Relaxed);
        let mut mars = Fake::default();
        let s = update_with(&d, &mut mars, 1_797_000_000, &cancel, &mut |_, _| {});
        assert_eq!(s.failure.as_deref(), Some("stopped"));
        assert!(mars.asked.is_empty());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_search_answer_lists_every_station_sharing_the_mmsi() {
        let v = parse_search(include_str!("testdata/search_002241022.html")).unwrap();
        let names: Vec<&str> = v.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "CORUNA RADIO",
                "FINISTERRE RADIO",
                "MACHICHACO RADIO",
                "MADRID RADIO",
                "RCC CORUNA"
            ]
        );
        assert_eq!(
            v[0],
            Listed {
                id: 273,
                name: "CORUNA RADIO".into(),
                mmsi: "002241022".into(),
                services: "DSC-WATCH, MED-ADVICE, METEO, NOTICE-NAV, CP".into(),
            }
        );
        assert_eq!(v[4].id, 3075);
        assert_eq!(v[4].services, "RCC(s)");
        assert!(v.iter().all(|l| l.mmsi == "002241022"));
    }

    #[test]
    fn a_search_without_records_is_empty_and_another_page_an_error() {
        assert_eq!(
            parse_search(include_str!("testdata/search_none.html")),
            Ok(vec![])
        );
        assert!(parse_search("<html><title>Azure WAF</title></html>").is_err());
    }

    #[test]
    #[ignore = "network: asks the ITU's MARS"]
    fn mars_on_the_network_has_coruna_radio() {
        let mut web = Web::new(Arc::new(AtomicBool::new(false)));
        let f = look_up(&mut web, "002241022").unwrap();
        assert!(f.name.unwrap().contains("CORUNA RADIO"));
        let (lat, lon) = f.position.unwrap();
        assert!(
            (lat - 43.45).abs() < 0.5 && (lon + 8.28).abs() < 0.5,
            "{lat} {lon}"
        );
        assert_eq!(look_up(&mut web, "009999999").unwrap(), Found::default());
    }

    #[test]
    fn a_station_page_gives_its_position_in_degrees() {
        // 43 27 10 N, 008 17 00 W
        let (lat, lon) = parse_station(include_str!("testdata/station_coruna.html")).unwrap();
        assert!((lat - 43.452_778).abs() < 1e-6, "{lat}");
        assert!((lon + 8.283_333).abs() < 1e-6, "{lon}");
        // 30 19 45 N, 048 16 55 E
        let (lat, lon) = parse_station(include_str!("testdata/station_abadan.html")).unwrap();
        assert!((lat - 30.329_167).abs() < 1e-6, "{lat}");
        assert!((lon - 48.281_944).abs() < 1e-6, "{lon}");
        // Sabang Radio is registered without one.
        assert_eq!(
            parse_station(include_str!("testdata/station_sabang.html")),
            None
        );
        assert_eq!(parse_station("<html></html>"), None);
    }
}
