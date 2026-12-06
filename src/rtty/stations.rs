//! The RTTY station table (DSQrust 0.3.10, ShellSDR 0.4.44) and which
//! station sent an entry (DSQrust 0.4.3, ShellSDR 0.4.44, spec 52). Built
//! in: the Deutscher Wetterdienst's transmitters at Pinneberg. The user's
//! file `<message_dir>/stations/rtty_stations.csv` (columns
//! `call,name,country,lat,lon,khz`, in any order) adds stations; a row with
//! a call already in the table replaces it.
//!
//! RTTY has no transmitter letter: an entry is tied to a station by the
//! call after `DE`, the frequency (within 0.5 kHz) or the weather service
//! whose bulletin it is (the originator of a WMO heading,
//! `FQEW77 EDZW 300600`: `ED` is Germany). Each station so tied is scored
//! as NAVTEX's ([`crate::navtex::identify`]): what the text is about, how
//! far it is from the receiver, its call among the text's words, and the
//! call heard on the same frequency earlier the same day.

use std::path::{Path, PathBuf};

use crate::navtex::identify::{self, About, Candidate, Evidence};

const BUILTIN: &str = include_str!("data/stations.csv");
/// The user's table, in `<message_dir>/stations/`.
pub const USER_FILE: &str = "rtty_stations.csv";

/// What a weather service's bulletin may be about (km).
const RANGE_KM: f64 = 3000.0;
/// The lowest score a station is taken with.
const ACCEPT: f64 = 1.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    pub call: String,
    pub name: String,
    pub country: String,
    pub lat: f64,
    pub lon: f64,
    /// Its frequency (kHz); 0 when found by its call only.
    pub khz: f64,
    /// From the user's file.
    pub user: bool,
}

/// How an entry's station was found: what tied it first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The call after `DE`.
    Call,
    /// The frequency.
    Freq,
    /// The weather service whose bulletin it is.
    Origin,
}

impl How {
    /// For the detail: `by its call`.
    pub fn label(self) -> &'static str {
        match self {
            How::Call => "by its call",
            How::Freq => "by the frequency",
            How::Origin => "by the bulletin's origin",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Stations {
    list: Vec<Station>,
}

fn parse_rows(text: &str, user: bool) -> (Vec<Station>, Vec<String>) {
    let rows = crate::dsc::csv::parse(text);
    let (mut out, mut bad) = (Vec::new(), Vec::new());
    let Some(head) = rows.first() else {
        return (out, bad);
    };
    let col = |name: &str| {
        head.iter()
            .position(|h| h.trim().eq_ignore_ascii_case(name))
    };
    let cols: Vec<Option<usize>> = ["call", "name", "country", "lat", "lon", "khz"]
        .iter()
        .map(|n| col(n))
        .collect();
    for (n, r) in rows.iter().enumerate().skip(1) {
        let get = |i: usize| {
            cols[i]
                .and_then(|c| r.get(c))
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let (Ok(lat), Ok(lon)) = (get(3).parse::<f64>(), get(4).parse::<f64>()) else {
            bad.push(format!("line {}: no lat, lon", n + 1));
            continue;
        };
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            bad.push(format!("line {}: lat, lon out of range", n + 1));
            continue;
        }
        let call = get(0).to_ascii_uppercase();
        if call.is_empty() {
            bad.push(format!("line {}: no call", n + 1));
            continue;
        }
        out.push(Station {
            call,
            name: get(1),
            country: get(2),
            lat,
            lon,
            khz: get(5).parse().unwrap_or(0.0),
            user,
        });
    }
    (out, bad)
}

/// The call after `DE` in a text (`CQ CQ DE DDK2 DDK2` → `DDK2`).
pub fn de_call(text: &str) -> Option<String> {
    let words: Vec<&str> = text.split_whitespace().collect();
    words
        .windows(2)
        .find(|w| w[0].eq_ignore_ascii_case("DE"))
        .map(|w| {
            w[1].trim_matches(|c: char| !c.is_ascii_alphanumeric())
                .to_ascii_uppercase()
        })
        .filter(|c| {
            c.len() >= 3
                && c.len() <= 8
                && c.chars().any(|x| x.is_ascii_digit())
                && c.chars().any(|x| x.is_ascii_alphabetic())
        })
}

/// The originator of a WMO bulletin heading in the text's first lines
/// (`FQEW77 EDZW 300600` → `EDZW`).
pub fn wmo_origin(text: &str) -> Option<String> {
    text.lines().take(4).find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        let [tt, cccc, yygggg, ..] = w[..] else {
            return None;
        };
        let tt_ok = tt.len() == 6
            && tt[..4].chars().all(|c| c.is_ascii_uppercase())
            && tt[4..].chars().all(|c| c.is_ascii_digit());
        let cccc_ok = cccc.len() == 4 && cccc.chars().all(|c| c.is_ascii_uppercase());
        let time_ok = yygggg.len() == 6 && yygggg.chars().all(|c| c.is_ascii_digit());
        (tt_ok && cccc_ok && time_ok).then(|| cccc.to_string())
    })
}

/// The country of an ICAO location indicator (a WMO originator), by its
/// prefix; the weather services heard on RTTY and their neighbours.
pub fn origin_country(cccc: &str) -> Option<&'static str> {
    const PREFIXES: &[(&str, &str)] = &[
        ("ED", "Germany"),
        ("ET", "Germany"),
        ("EG", "United Kingdom"),
        ("EI", "Ireland"),
        ("EK", "Denmark"),
        ("EN", "Norway"),
        ("ES", "Sweden"),
        ("EF", "Finland"),
        ("EE", "Estonia"),
        ("EV", "Latvia"),
        ("EY", "Lithuania"),
        ("EP", "Poland"),
        ("EH", "Netherlands"),
        ("EB", "Belgium"),
        ("LF", "France"),
        ("LE", "Spain"),
        ("LP", "Portugal"),
        ("LI", "Italy"),
        ("LG", "Greece"),
        ("LT", "Turkey"),
        ("LB", "Bulgaria"),
        ("LR", "Romania"),
        ("LD", "Croatia"),
        ("LM", "Malta"),
        ("LC", "Cyprus"),
        ("UU", "Russia"),
        ("UL", "Russia"),
        ("UR", "Russia"),
        ("UK", "Ukraine"),
        ("BI", "Iceland"),
        ("RJ", "Japan"),
        ("K", "United States"),
        ("C", "Canada"),
    ];
    PREFIXES
        .iter()
        .find(|(p, _)| cccc.starts_with(p))
        .map(|(_, c)| *c)
}

/// The call heard after `DE` on `khz` (within 0.5 kHz) before `utc` the
/// same day, from earlier entries `(khz, start, text)`, the latest first
/// found.
pub fn earlier_call<'a>(
    earlier: impl DoubleEndedIterator<Item = (f64, i64, &'a str)>,
    khz: f64,
    utc: i64,
) -> Option<String> {
    earlier
        .rev()
        .filter(|(k, t, _)| (k - khz).abs() <= 0.5 && *t <= utc && utc - t <= 18 * 3600)
        .find_map(|(_, _, text)| de_call(text))
}

/// What [`Stations::identify`] is asked.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    pub khz: f64,
    /// The entry's start (UTC s).
    pub utc: f64,
    pub text: &'a str,
    /// The receiver.
    pub loc: Option<(f64, f64)>,
    /// The call heard on the frequency earlier ([`earlier_call`]).
    pub earlier: Option<&'a str>,
}

/// Its answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict<'a> {
    pub station: Option<&'a Station>,
    pub how: How,
    pub score: f64,
    /// Why, for the detail.
    pub why: String,
    /// What the text is about.
    pub about: Option<About>,
}

impl Stations {
    pub fn builtin() -> Self {
        Self {
            list: parse_rows(BUILTIN, false).0,
        }
    }

    pub fn user_path(message_dir: &Path) -> PathBuf {
        message_dir.join("stations").join(USER_FILE)
    }

    /// The built-in table with the user's file over it, and what in the
    /// file could not be read.
    pub fn load(message_dir: &Path) -> (Self, Vec<String>) {
        let mut s = Self::builtin();
        let path = Self::user_path(message_dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return (s, Vec::new());
        };
        let (user, bad) = parse_rows(&text, true);
        for u in user {
            s.list.retain(|b| b.call != u.call);
            s.list.push(u);
        }
        (
            s,
            bad.into_iter()
                .map(|b| format!("{}: {b}", path.display()))
                .collect(),
        )
    }

    pub fn all(&self) -> &[Station] {
        &self.list
    }

    pub fn for_call(&self, call: &str) -> Option<&Station> {
        let call = call.to_ascii_uppercase();
        self.list.iter().find(|s| s.call == call)
    }

    /// The station of an entry heard on `khz` with `text`, without a
    /// location or what came before (the map's markers).
    pub fn for_entry(&self, khz: f64, text: &str) -> Option<(&Station, How)> {
        let v = self.identify(&Query {
            khz,
            utc: 0.0,
            text,
            loc: None,
            earlier: None,
        });
        v.station.map(|s| (s, v.how))
    }

    /// The station of an entry (spec 52): each station tied to it by the
    /// call after `DE` (6 points), its frequency (4) or the bulletin's
    /// weather service (3) is scored on what the text is about, its
    /// distance, its call among the text's words (1.5) and the call heard
    /// on the frequency earlier (2); the best is taken from [`ACCEPT`] up.
    pub fn identify(&self, q: &Query) -> Verdict<'_> {
        let ev = Evidence::read(q.text);
        let about = ev.about();
        let de = de_call(q.text);
        let origin = wmo_origin(q.text);
        let origin_land = origin.as_deref().and_then(origin_country);
        let words: Vec<String> = q
            .text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .take(4000)
            .map(str::to_ascii_uppercase)
            .collect();
        let mut best: Option<(f64, &Station, How, Vec<String>)> = None;
        for s in &self.list {
            let mut why = Vec::new();
            let mut tie: Option<(How, f64)> = None;
            let mut add = |how: How, p: f64, w: String, why: &mut Vec<String>| {
                why.push(w);
                tie = Some(match tie {
                    Some((h, q)) => (h, q + p),
                    None => (how, p),
                });
            };
            if de.as_deref() == Some(s.call.as_str()) {
                add(How::Call, 6.0, format!("DE {}", s.call), &mut why);
            }
            if s.khz > 0.0 && (s.khz - q.khz).abs() <= 0.5 {
                add(
                    How::Freq,
                    4.0,
                    format!("its frequency {} kHz", s.khz),
                    &mut why,
                );
            }
            if let (Some(o), Some(land)) = (&origin, origin_land)
                && s.country.eq_ignore_ascii_case(land)
            {
                add(
                    How::Origin,
                    3.0,
                    format!("a bulletin of {land} ({o})"),
                    &mut why,
                );
            }
            let Some((how, anchor)) = tie else { continue };
            let mut extra = 0.0;
            if de.as_deref() != Some(s.call.as_str()) && words.contains(&s.call) {
                extra += 1.5;
                why.push("its call in the text".to_string());
            }
            let c = Candidate {
                pos: (s.lat, s.lon),
                range_km: RANGE_KM,
                hf: true,
                named: false,
                out_of_service: false,
                remembered: q.earlier.is_some_and(|e| e.eq_ignore_ascii_case(&s.call)),
                base: 0.0,
            };
            let sc = identify::score(&c, &ev, q.loc, q.utc);
            why.extend(sc.why);
            let total = anchor + extra + sc.score;
            if best.as_ref().is_none_or(|b| total > b.0) {
                best = Some((total, s, how, why));
            }
        }
        match best {
            Some((score, s, how, why)) if score >= ACCEPT => Verdict {
                station: Some(s),
                how,
                score,
                why: why.join("; "),
                about,
            },
            _ => Verdict {
                station: None,
                how: How::Freq,
                score: f64::NEG_INFINITY,
                why: String::new(),
                about,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask<'a>(s: &'a Stations, khz: f64, text: &'a str, earlier: Option<&'a str>) -> Verdict<'a> {
        s.identify(&Query {
            khz,
            utc: 1_796_018_400.0,
            text,
            loc: Some((54.69, 25.28)),
            earlier,
        })
    }

    fn call(v: &Verdict) -> Option<String> {
        v.station.map(|s| s.call.clone())
    }

    #[test]
    fn the_call_after_de_is_found() {
        assert_eq!(
            de_call("RYRYRY CQ CQ DE DDK2 DDK2 QSX").as_deref(),
            Some("DDK2")
        );
        assert_eq!(de_call("de dl1abc pse k").as_deref(), Some("DL1ABC"));
        assert_eq!(de_call("WIND DE NORTE 20 KT"), None, "a word, not a call");
        assert_eq!(de_call("no call here"), None);
    }

    #[test]
    fn a_wmo_heading_gives_the_weather_service() {
        assert_eq!(
            wmo_origin("ZCZC 388\nFQEW77 EDZW 300600\n\nWEATHER").as_deref(),
            Some("EDZW")
        );
        assert_eq!(wmo_origin("FQEW77 EDZW 3006"), None);
        assert_eq!(origin_country("EDZW"), Some("Germany"));
        assert_eq!(origin_country("KWBC"), Some("United States"));
        assert_eq!(origin_country("ZZZZ"), None);
    }

    #[test]
    fn an_entry_finds_its_station_by_call_then_by_frequency() {
        let s = Stations::builtin();
        let v = ask(&s, 7000.0, "CQ DE DDH7", None);
        assert_eq!((call(&v).as_deref(), v.how), (Some("DDH7"), How::Call));
        let v = ask(&s, 10100.6, "FQEW77 EDZW 300600\nWESTERN BALTIC", None);
        assert_eq!((call(&v).as_deref(), v.how), (Some("DDK9"), How::Freq));
        assert!(v.why.contains("a bulletin of Germany (EDZW)"), "{}", v.why);
        assert!(ask(&s, 9000.0, "", None).station.is_none());
        assert!(s.all().iter().all(|x| x.name.contains("Pinneberg")));
    }

    #[test]
    fn a_bulletin_of_its_service_off_its_frequencies_and_elsewhere() {
        let s = Stations::builtin();
        // off every DWD frequency, a DWD bulletin: a DWD transmitter, by
        // its origin
        let v = ask(&s, 9000.0, "FQEW77 EDZW 300600\nGERMAN BIGHT", None);
        assert_eq!(v.how, How::Origin);
        // a text about far waters on a DWD frequency, without a heading
        // or a call: still the frequency's, but lower
        let near = ask(&s, 7646.0, "GERMAN BIGHT SKAGERRAK", None).score;
        let far = ask(&s, 7646.0, "GULF OF MEXICO CARIBBEAN", None).score;
        assert!(far < near - 3.0, "{near} {far}");
        // the call heard on the frequency earlier counts
        let before = ask(&s, 7646.0, "", None).score;
        assert_eq!(ask(&s, 7646.0, "", Some("DDH7")).score, before + 2.0);
        assert_eq!(
            earlier_call(
                [(7646.0, 100, "CQ DE DDH7"), (4583.0, 200, "CQ DE DDK2")].into_iter(),
                7646.2,
                300
            )
            .as_deref(),
            Some("DDH7")
        );
    }

    #[test]
    fn the_users_file_adds_and_replaces_stations() {
        let dir = std::env::temp_dir().join(format!("rtty-st-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stations")).unwrap();
        std::fs::write(
            Stations::user_path(&dir),
            "call,name,lat,lon,khz\nDL1ABC,Me,54.7,25.3,14085\nDDK2,Elsewhere,50,10,4583\nBAD,x,y,1,\n",
        )
        .unwrap();
        let (s, notes) = Stations::load(&dir);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert_eq!(s.for_call("dl1abc").unwrap().name, "Me");
        let k = s.for_call("DDK2").unwrap();
        assert!(k.user && k.lat == 50.0);
        assert_eq!(s.all().iter().filter(|x| x.call == "DDK2").count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
