//! NAVTEX and SITOR-B stations (spec 34.5, 52): the built-in table, the
//! user's own CSV, and which station a message or a free text came from.
//!
//! The built-in table (0.4.44) is the ITU's list of the coast stations in
//! the NAVTEX service (List of Coast Stations, Table 4, GMDSS.1/Circ.21 of
//! 2017: 518 kHz, 490 kHz and the national 486 and 424 kHz, with each
//! station's range and status), the calls taken from fldigi's
//! `NAVTEX_Stations.csv`, and fldigi's HF senders. A message's station is
//! chosen by [`Stations::identify`]: the stations with its letter on its
//! frequency, scored by [`super::identify`] on what the text is about, how
//! far they are and what was found earlier the same day.
//!
//! A text that names its sender (`MONDOLFO RADIO`, `STATHMOS KERKYRA`;
//! the forms in `data/senders.csv`, the user's own in
//! `<message_dir>/stations/navtex_senders.csv`) is that station's, whatever
//! its letter (0.5.20): a letter misread, or a receiver that heard another
//! frequency than its label says.

use std::path::{Path, PathBuf};

use super::identify::{self, ACCEPT, About, Candidate, Evidence, NM_KM, Recent, SURE};

/// The built-in table:
/// `khz,letter,call,name,country,navarea,lat,lon,lang,range_nm,status`.
const BUILTIN: &str = include_str!("data/stations.csv");
/// The user's table, in `<message_dir>/stations/`.
pub const USER_FILE: &str = "navtex_stations.csv";
/// What naming the sender adds to a station's score: more than anything
/// else can (0.5.20).
const SENDER_POINTS: f64 = 8.0;
/// How a text names its sender: `pattern,station` (0.5.20).
const SENDERS: &str = include_str!("data/senders.csv");
/// The user's own forms, in `<message_dir>/stations/`.
pub const USER_SENDERS: &str = "navtex_senders.csv";
/// How many of a text's first lines a sender is looked for in.
const SENDER_LINES: usize = 6;

/// A medium wave station's range when the table gives none (NM).
const DEFAULT_RANGE_NM: f64 = 300.0;
/// An HF sender's: what it is about may be far (km).
const HF_RANGE_KM: f64 = 2500.0;

/// One station.
#[derive(Debug, Clone, PartialEq)]
pub struct Station {
    /// Its frequency (kHz); 0 for an HF sender found by its call.
    pub khz: f64,
    pub letter: Option<char>,
    pub call: String,
    pub name: String,
    pub country: String,
    pub navarea: String,
    pub lat: f64,
    pub lon: f64,
    pub lang: String,
    /// Its range (NM) as the ITU list gives it; None: not given.
    pub range_nm: Option<f64>,
    /// The ITU list's status (`Operational`, `Planned`, ...); empty: not
    /// given.
    pub status: String,
    /// From the user's file.
    pub user: bool,
}

impl Station {
    /// Not in service as the list says: planned, not operational, on trial.
    pub fn out_of_service(&self) -> bool {
        let s = self.status.to_ascii_lowercase();
        s.starts_with("non")
            || s.starts_with("not")
            || s.starts_with("planned")
            || s.contains("trial")
    }

    /// Its range (km): the list's, else a default for its band.
    pub fn range_km(&self) -> f64 {
        match self.range_nm {
            Some(r) => r * NM_KM,
            None if self.khz > 3000.0 || self.khz == 0.0 => HF_RANGE_KM,
            None => DEFAULT_RANGE_NM * NM_KM,
        }
    }
}

/// How a station was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Its letter on its frequency.
    Letter,
    /// The letter of the slot the message came in (B1 unreadable).
    Slot,
    /// The call after `DE`.
    Call,
    /// Another letter than the one read: the letter read does not fit the
    /// time, the slot's letter and the text do (0.4.44).
    Text,
    /// The text names its sender (`MONDOLFO RADIO`), though no station of
    /// that name has the letter on the frequency (0.5.20).
    Name,
}

impl How {
    pub fn name(self) -> &'static str {
        match self {
            How::Letter => "letter",
            How::Slot => "slot",
            How::Call => "call",
            How::Text => "text",
            How::Name => "name",
        }
    }

    pub fn from_name(s: &str) -> Option<How> {
        match s {
            "letter" => Some(How::Letter),
            "slot" => Some(How::Slot),
            "call" => Some(How::Call),
            "text" => Some(How::Text),
            "name" => Some(How::Name),
            _ => None,
        }
    }
}

/// The station table.
#[derive(Debug, Clone, Default)]
pub struct Stations {
    list: Vec<Station>,
    senders: Vec<Sender>,
}

/// A form a text names its sender by: words, `{NAME}` for a station's name,
/// else the station it names (`UKRAINE COASTAL WARNING`: Odessa).
#[derive(Debug, Clone, PartialEq)]
struct Sender {
    words: Vec<String>,
    station: String,
}

/// The `{name}` of a sender's form.
const NAME: &str = "{NAME}";

/// Reads `pattern,station` rows (lines starting with `#` are notes).
fn parse_senders(text: &str) -> Vec<Sender> {
    let body: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    let rows = crate::dsc::csv::parse(&body);
    let Some(head) = rows.first() else {
        return Vec::new();
    };
    let col = |n: &str| head.iter().position(|h| h.trim().eq_ignore_ascii_case(n));
    let (Some(p), st) = (col("pattern"), col("station")) else {
        return Vec::new();
    };
    rows.iter()
        .skip(1)
        .filter_map(|r| {
            let pat = r.get(p)?.trim().to_ascii_uppercase();
            let words: Vec<String> = pat
                .split_whitespace()
                .map(|w| {
                    if w == NAME {
                        w.to_string()
                    } else {
                        w.chars().filter(char::is_ascii_alphabetic).collect()
                    }
                })
                .filter(|w: &String| !w.is_empty())
                .collect();
            let station = st
                .and_then(|i| r.get(i))
                .map(|x| x.trim().to_string())
                .unwrap_or_default();
            let named = words.iter().any(|w| w == NAME);
            // a form must name a station: by `{name}` or its column
            (!words.is_empty() && (named || !station.is_empty()))
                .then_some(Sender { words, station })
        })
        .collect()
}

/// A word of a sender's form as received: the same, or a letter off in a
/// word of four or more (`RZDIO`).
fn word_like(text: &str, key: &str) -> bool {
    text == key
        || (key.len() >= 4
            && text.len().abs_diff(key.len()) <= 1
            && identify::levenshtein(text, key) <= 1)
}

/// A word of a station's name as received: a letter off in a word of four
/// or more, two in one of seven or more (`VNNDOLFO`).
fn name_like(text: &str, key: &str) -> bool {
    let d = if key.len() >= 7 { 2 } else { 1 };
    text == key
        || (text.len() >= 4
            && text.len().abs_diff(key.len()) <= d
            && identify::levenshtein(text, key) <= d)
}

/// The NAVTEX slot letter of a UTC time: A at 00:00, B at 00:10 ... X at
/// 03:50, again every 4 hours.
pub fn slot_letter(utc: f64) -> char {
    let min = (utc.rem_euclid(86_400.0) / 60.0) as u32 % 240;
    (b'A' + (min / 10) as u8) as char
}

/// Whether a message starting at `utc` fits the slot of `letter`: from two
/// minutes before it to twelve after its start (a broadcast takes its ten
/// minutes; the clocks differ a little).
pub fn slot_fits(letter: char, utc: f64) -> bool {
    if !letter.is_ascii_uppercase() || letter > 'X' {
        return false;
    }
    let min = (utc.rem_euclid(14_400.0) / 60.0).floor() as i64;
    let start = (letter as i64 - 'A' as i64) * 10;
    let d = (min - start).rem_euclid(240);
    d <= 12 || d >= 238
}

/// The letters whose slot `utc` fits (one or two).
pub fn slot_letters(utc: f64) -> Vec<char> {
    ('A'..='X').filter(|&c| slot_fits(c, utc)).collect()
}

/// Words of station names that say nothing of which one it is.
const GENERIC: &[&str] = &[
    "RADIO",
    "POINT",
    "ISLAND",
    "CROSS",
    "COAST",
    "COASTGUARD",
    "HEAD",
    "PORT",
    "CAPE",
    "CABO",
    "ISLA",
    "LAKE",
    "PASS",
    "MARINA",
    "SANTA",
    "SANTO",
    "SAINT",
    "NORTH",
    "SOUTH",
    "EAST",
    "WEST",
    "THAMES",
    "FRANCE",
];

/// The words that name a station: four letters or more, not generic, not
/// in a `(for ...)` note.
fn name_keys(name: &str) -> Vec<String> {
    let mut n = name.to_ascii_uppercase();
    if let Some(i) = n.find("(FOR ") {
        n.truncate(i);
    }
    n.split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| w.len() >= 4 && !GENERIC.contains(w))
        .map(str::to_string)
        .collect()
}

/// Whether `text` names the station: a word of the text within edit
/// distance 1 of a word of its name (fldigi's rule, by words so
/// "LAS PALMAS" is found by "PALMAS"; generic words such as RADIO left
/// out).
pub fn named_in(text: &str, name: &str) -> bool {
    let keys = name_keys(name);
    if keys.is_empty() {
        return false;
    }
    identify::words(text)
        .iter()
        .filter(|w| w.len() >= 4)
        .any(|w| {
            keys.iter()
                .any(|k| w == k || identify::levenshtein(w, k) <= 1)
        })
}

/// Whether a station's frequency is the one received on: within 1%, or
/// both HF (above 3 MHz).
fn same_channel(station_khz: f64, khz: f64) -> bool {
    station_khz > 0.0
        && ((khz - station_khz).abs() <= station_khz * 0.01
            || (station_khz > 3000.0 && khz > 3000.0))
}

/// Medium wave, where the letters follow the slots.
fn slotted(khz: f64) -> bool {
    (400.0..=600.0).contains(&khz)
}

fn parse_rows(text: &str, user: bool) -> (Vec<Station>, Vec<String>) {
    let rows = crate::dsc::csv::parse(text);
    let mut out = Vec::new();
    let mut bad = Vec::new();
    let Some(head) = rows.first() else {
        return (out, bad);
    };
    let col = |name: &str| {
        head.iter()
            .position(|h| h.trim().eq_ignore_ascii_case(name))
    };
    let cols: Vec<Option<usize>> = [
        "khz", "letter", "call", "name", "country", "navarea", "lat", "lon", "lang", "range_nm",
        "status",
    ]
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
        let lat = get(6).parse::<f64>();
        let lon = get(7).parse::<f64>();
        let (Ok(lat), Ok(lon)) = (lat, lon) else {
            bad.push(format!("line {}: no lat, lon", n + 1));
            continue;
        };
        if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
            bad.push(format!("line {}: lat, lon out of range", n + 1));
            continue;
        }
        out.push(Station {
            khz: get(0).parse().unwrap_or(0.0),
            letter: get(1)
                .chars()
                .next()
                .map(|c| c.to_ascii_uppercase())
                .filter(char::is_ascii_uppercase),
            call: get(2).to_ascii_uppercase(),
            name: get(3),
            country: get(4),
            navarea: get(5),
            lat,
            lon,
            lang: get(8),
            range_nm: get(9).parse::<f64>().ok().filter(|r| *r > 0.0),
            status: get(10),
            user,
        });
    }
    (out, bad)
}

/// What [`Stations::identify`] is asked.
#[derive(Debug, Clone, Copy)]
pub struct Query<'a> {
    pub khz: f64,
    /// The transmitter letter as read (None: unreadable).
    pub b1: Option<char>,
    /// The message's start (UTC s).
    pub utc: f64,
    pub text: &'a str,
    /// The receiver.
    pub loc: Option<(f64, f64)>,
}

/// Its answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict<'a> {
    pub station: Option<&'a Station>,
    pub how: How,
    /// The letter taken (the one read, or the slot's).
    pub letter: Option<char>,
    pub score: f64,
    /// Ahead of every other station by [`SURE`] and scored at least that:
    /// remembered for its letter.
    pub sure: bool,
    /// Why, for the detail (`named in the text; the text's positions 40 km
    /// from it`).
    pub why: String,
    /// What the text is about.
    pub about: Option<About>,
}

impl Stations {
    /// The built-in table.
    pub fn builtin() -> Self {
        Self {
            list: parse_rows(BUILTIN, false).0,
            senders: parse_senders(SENDERS),
        }
    }

    /// The sender a text names in its first lines: the form as written and
    /// the station's name.
    pub fn sender(&self, text: &str) -> Option<(String, String)> {
        let lines = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .take(SENDER_LINES);
        for line in lines {
            let w = identify::words(line);
            for i in 0..w.len() {
                for f in &self.senders {
                    if let Some((n, name)) = self.form_at(f, &w[i..]) {
                        return Some((w[i..i + n].join(" "), name));
                    }
                }
            }
        }
        None
    }

    /// Whether the words start with the form: how many words it took and
    /// the station it names.
    fn form_at(&self, f: &Sender, w: &[String]) -> Option<(usize, String)> {
        if w.len() < f.words.len() {
            return None;
        }
        let mut name = (!f.station.is_empty()).then(|| f.station.clone());
        for (k, t) in f.words.iter().zip(w) {
            if k == NAME {
                let st = self
                    .list
                    .iter()
                    .find(|s| name_keys(&s.name).iter().any(|key| name_like(t, key)))?;
                name = Some(st.name.clone());
            } else if !word_like(t, k) {
                return None;
            }
        }
        name.map(|n| (f.words.len(), n))
    }

    /// The user's file in `<message_dir>/stations/`.
    pub fn user_path(message_dir: &Path) -> PathBuf {
        message_dir.join("stations").join(USER_FILE)
    }

    /// The built-in table with the user's file over it (a user row replaces
    /// a built-in one with the same frequency, letter and name, or, without
    /// a letter, the same call); notes on rows that could not be read.
    pub fn load(message_dir: &Path) -> (Self, Vec<String>) {
        let mut s = Self::builtin();
        // the user's forms of naming a sender first
        if let Ok(t) = std::fs::read_to_string(message_dir.join("stations").join(USER_SENDERS)) {
            let mut own = parse_senders(&t);
            own.append(&mut s.senders);
            s.senders = own;
        }
        let path = Self::user_path(message_dir);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return (s, Vec::new());
        };
        let (user, bad) = parse_rows(&text, true);
        for u in user {
            s.list.retain(|b| {
                let same = match u.letter {
                    Some(_) => {
                        b.letter == u.letter
                            && (b.khz - u.khz).abs() < 0.05
                            && b.name.eq_ignore_ascii_case(&u.name)
                    }
                    None => b.letter.is_none() && !u.call.is_empty() && b.call == u.call,
                };
                !same
            });
            s.list.push(u);
        }
        let notes = bad
            .into_iter()
            .map(|b| format!("{}: {b}", path.display()))
            .collect();
        (s, notes)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }

    pub fn all(&self) -> &[Station] {
        &self.list
    }

    /// The station of a message (spec 52). The stations with the letter
    /// read on the frequency are scored; on medium wave, when that letter's
    /// slot is not the time's, the slot's letters' stations are scored too,
    /// a little less (a letter misread), and the letter read loses a point.
    /// An unreadable letter is the slot's. The best is taken when it scores
    /// [`ACCEPT`] or more and, without a location or text to tell them
    /// apart, no other scores the same. `recent` holds what was found
    /// earlier the same day.
    pub fn identify(&self, q: &Query, recent: &Recent) -> Verdict<'_> {
        let ev = Evidence::read(q.text);
        let about = ev.about();
        // the sender the text names (0.5.20)
        let sender = self.sender(q.text);
        let mf = slotted(q.khz);
        // (letter, how, base)
        let mut letters: Vec<(char, How, f64)> = Vec::new();
        match q.b1 {
            Some(c) => {
                let fits = !mf || slot_fits(c, q.utc);
                letters.push((c, How::Letter, if fits { 0.0 } else { -1.0 }));
                if !fits {
                    for l in slot_letters(q.utc) {
                        if l != c {
                            letters.push((l, How::Text, -2.5));
                        }
                    }
                }
            }
            None => {
                let ls = if mf {
                    slot_letters(q.utc)
                } else {
                    vec![slot_letter(q.utc)]
                };
                for l in ls {
                    letters.push((l, How::Slot, 0.0));
                }
            }
        }
        let mut scored: Vec<(f64, &Station, How, char, identify::Scored)> = Vec::new();
        for &(l, how, base) in &letters {
            for s in self
                .list
                .iter()
                .filter(|s| s.letter == Some(l) && same_channel(s.khz, q.khz))
            {
                let c = Candidate {
                    pos: (s.lat, s.lon),
                    range_km: s.range_km(),
                    hf: s.khz > 3000.0,
                    named: named_in(q.text, &s.name),
                    out_of_service: s.out_of_service(),
                    remembered: recent.get(q.khz, Some(l), q.utc) == Some(s.name.as_str()),
                    base,
                };
                let mut sc = identify::score(&c, &ev, q.loc, q.utc);
                if let Some((form, _)) = sender.as_ref().filter(|(_, n)| *n == s.name) {
                    sc.score += SENDER_POINTS;
                    sc.far = false;
                    sc.why.insert(0, format!("named as the sender ({form})"));
                }
                scored.push((sc.score, s, how, l, sc));
            }
        }
        // what the text is about is not its waters (0.5.20)
        scored.retain(|x| !x.4.far);
        // the same station twice (in two NAVAREAs): its best
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.dedup_by(|b, a| a.1.name == b.1.name && a.1.lat == b.1.lat && a.1.lon == b.1.lon);
        let unknown = |how: How| Verdict {
            station: None,
            how,
            letter: q.b1.or_else(|| letters.first().map(|l| l.0)),
            score: f64::NEG_INFINITY,
            sure: false,
            why: String::new(),
            about: about.clone(),
        };
        // the sender named, though no station of its name has the letter here
        if let Some((form, name)) = &sender
            && !scored.iter().any(|x| x.1.name == *name)
            && let Some(v) = self.by_name(q, form, name, about.clone())
        {
            return v;
        }
        let Some(best) = scored.first() else {
            return unknown(if q.b1.is_some() {
                How::Letter
            } else {
                How::Slot
            });
        };
        let next = scored.get(1).map_or(f64::NEG_INFINITY, |n| n.0);
        let tied = next >= best.0 - 1e-9;
        if best.0 < ACCEPT || (tied && q.loc.is_none() && !best.4.by_text) {
            return unknown(best.2);
        }
        let mut why = best.4.why.clone();
        if best.2 == How::Text {
            why.insert(
                0,
                format!(
                    "the letter read ({}) is not the time's, slot {} is",
                    q.b1.map(String::from).unwrap_or_default(),
                    best.3
                ),
            );
        }
        Verdict {
            station: Some(best.1),
            how: best.2,
            letter: Some(best.3),
            score: best.0,
            sure: best.0 >= SURE && best.0 - next >= SURE,
            why: why.join("; "),
            about,
        }
    }

    /// The station a text names as its sender (`form`), by its row that
    /// fits best: the letter read on the frequency, the letter on another
    /// medium wave frequency (a receiver labelled 518 kHz that heard 490),
    /// the frequency, else any.
    fn by_name(
        &self,
        q: &Query,
        form: &str,
        name: &str,
        about: Option<About>,
    ) -> Option<Verdict<'_>> {
        let rows: Vec<&Station> = self.list.iter().filter(|s| s.name == name).collect();
        let letter = |s: &&&Station| q.b1.is_some() && s.letter == q.b1;
        let row = rows
            .iter()
            .find(|s| letter(s) && same_channel(s.khz, q.khz))
            .or_else(|| {
                rows.iter()
                    .find(|s| letter(s) && slotted(s.khz) && slotted(q.khz))
            })
            .or_else(|| rows.iter().find(|s| same_channel(s.khz, q.khz)))
            .or_else(|| rows.first())?;
        let mut why = vec![format!("named as the sender ({form})")];
        let l = |s: &Station| s.letter.map(String::from).unwrap_or_default();
        if !same_channel(row.khz, q.khz) {
            why.push(format!(
                "it sends {} on {} kHz, heard on {} kHz",
                l(row),
                row.khz,
                q.khz
            ));
        } else if row.letter != q.b1 {
            why.push(format!(
                "its letter here is {}, read {}",
                l(row),
                q.b1.map(String::from).unwrap_or_else(|| "none".into())
            ));
        }
        Some(Verdict {
            station: Some(*row),
            how: How::Name,
            letter: row.letter.or(q.b1),
            score: SENDER_POINTS,
            // remembered for its letter only where it sends it
            sure: same_channel(row.khz, q.khz) && row.letter == q.b1,
            why: why.join("; "),
            about,
        })
    }

    /// The station whose call is `call` (a free text's `DE`); a user row
    /// first.
    pub fn for_call(&self, call: &str) -> Option<&Station> {
        let call = call.to_ascii_uppercase();
        self.list
            .iter()
            .rev()
            .find(|s| !s.call.is_empty() && s.call == call)
    }
}

/// Each NAVAREA's name (a Roman number) and the middle of its stations in
/// the built-in table: where the map writes it (0.4.0). The areas' limits
/// are not drawn: there is no open, reliable table of them.
pub fn navarea_centres() -> Vec<(String, (f64, f64))> {
    let mut sum: std::collections::BTreeMap<String, (f64, f64, f64)> = Default::default();
    for st in Stations::builtin().all() {
        let a = st.navarea.trim();
        if a.is_empty() || !a.chars().all(|c| matches!(c, 'I' | 'V' | 'X')) {
            continue;
        }
        let (la, lo) = (st.lat.to_radians(), st.lon.to_radians());
        let e = sum.entry(a.to_string()).or_default();
        e.0 += la.cos() * lo.cos();
        e.1 += la.cos() * lo.sin();
        e.2 += la.sin();
    }
    sum.into_iter()
        .map(|(a, (x, y, z))| {
            (
                format!("NAVAREA {a}"),
                (z.atan2(x.hypot(y)).to_degrees(), y.atan2(x).to_degrees()),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Identifies every message of a folder of day files again, as the
    /// service does (a day at a time, what was found earlier remembered),
    /// one line each: `NAVTEX_DIR=... cargo test --lib navtex_corpus --
    /// --ignored --nocapture`. For weighing a change of the rules.
    #[test]
    #[ignore]
    fn navtex_corpus() {
        let Ok(dir) = std::env::var("NAVTEX_DIR") else {
            return;
        };
        let dir = std::path::PathBuf::from(dir);
        let (st, _) = Stations::load(&dir);
        let mut days: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().is_some_and(|x| x == "ndjson"))
            .collect();
        days.sort();
        for day in days {
            let mut recent = Recent::default();
            for line in std::fs::read_to_string(&day).unwrap_or_default().lines() {
                let Some(r) = crate::navtex::record::Record::from_line(line) else {
                    continue;
                };
                if r.kind != crate::navtex::frame::Kind::Message {
                    continue;
                }
                let loc = r.rx.or(Some((54.84, 23.83)));
                let utc = r.utc as f64;
                let v = st.identify(
                    &Query {
                        khz: r.khz,
                        b1: r.b1,
                        utc,
                        text: &r.text,
                        loc,
                    },
                    &recent,
                );
                if let (true, Some(s), Some(l)) = (v.sure, v.station, v.letter) {
                    recent.put(r.khz, Some(l), &s.name, utc);
                }
                let first: Vec<&str> = r
                    .text
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .take(3)
                    .collect();
                println!(
                    "ROW\t{}\t{}\t{}\t{}\t{}\t{}\t{:.1}\t{}\t{}\t{}",
                    crate::dsc::time::iso_utc(r.utc),
                    r.khz,
                    r.id,
                    r.b1.map(String::from).unwrap_or_default(),
                    v.station.map_or("-".to_string(), |s| format!(
                        "{} {}{}",
                        s.name,
                        s.khz,
                        s.letter.map(String::from).unwrap_or_default()
                    )),
                    v.how.name(),
                    v.score,
                    v.why.replace('\t', " "),
                    v.about
                        .as_ref()
                        .and_then(|a| a.name.clone())
                        .unwrap_or_default(),
                    first.join(" | ").replace('\t', " ")
                );
            }
        }
    }

    const VILNIUS: (f64, f64) = (54.687, 25.280);
    /// The receiver of the 2026-12-04 log.
    const RX: (f64, f64) = (54.84095, 23.8308);
    /// 2026-12-04 00:00 UTC.
    const DEC4: f64 = 1_796_342_400.0;

    fn at(h: f64, m: f64) -> f64 {
        DEC4 + h * 3600.0 + m * 60.0
    }

    fn ask<'a>(
        s: &'a Stations,
        khz: f64,
        b1: Option<char>,
        utc: f64,
        text: &'a str,
        loc: Option<(f64, f64)>,
    ) -> Verdict<'a> {
        s.identify(
            &Query {
                khz,
                b1,
                utc,
                text,
                loc,
            },
            &Recent::default(),
        )
    }

    fn name(v: &Verdict) -> Option<String> {
        v.station.map(|s| s.name.clone())
    }

    #[test]
    fn the_navareas_sit_among_their_stations() {
        let c = super::navarea_centres();
        let one = c.iter().find(|x| x.0 == "NAVAREA I").expect("NAVAREA I").1;
        assert!(one.0 > 50.0 && one.1 > -20.0 && one.1 < 30.0, "{one:?}");
        assert!(c.len() >= 8);
    }

    #[test]
    fn the_builtin_table_is_the_itu_list_and_the_hf_senders() {
        let s = Stations::builtin();
        assert_eq!(s.len(), 275);
        assert!(
            s.all()
                .iter()
                .all(|x| x.lat.abs() <= 90.0 && x.lon.abs() <= 180.0)
        );
        let t = s.all().iter().find(|x| x.name == "Tallinn").unwrap();
        assert_eq!(
            (t.khz, t.letter, t.range_nm),
            (518.0, Some('U'), Some(250.0))
        );
        let p = s
            .all()
            .iter()
            .find(|x| x.name == "Pinneberg" && x.khz == 518.0)
            .unwrap();
        assert_eq!(p.letter, Some('S'));
        assert!(
            s.all()
                .iter()
                .any(|x| x.name == "Arkhangelsk" && x.letter == Some('L'))
        );
        assert!(
            s.all()
                .iter()
                .find(|x| x.name == "Sao Vicente Radio")
                .unwrap()
                .out_of_service()
        );
        let svo = s.for_call("svo").unwrap();
        assert_eq!(svo.name, "Olympia Radio");
        assert_eq!(svo.letter, None);
        assert!(s.for_call("NOPE").is_none());
    }

    #[test]
    fn the_slot_letter_follows_the_clock() {
        assert_eq!(slot_letter(0.0), 'A');
        assert_eq!(slot_letter(10.0 * 60.0), 'B');
        assert_eq!(slot_letter(3.0 * 3600.0 + 55.0 * 60.0), 'X');
        assert_eq!(slot_letter(4.0 * 3600.0 + 9.0 * 60.0), 'A');
        assert_eq!(
            slot_letter(86_400.0 * 3.0 + 6.0 * 3600.0 + 34.0 * 60.0),
            'P'
        );
        assert!(slot_fits('F', at(0.0, 50.3)) && slot_fits('F', at(4.0, 57.0)));
        assert!(!slot_fits('F', at(1.0, 5.0)));
        assert_eq!(
            slot_letters(at(2.0, 0.25)),
            ['L', 'M'],
            "L's broadcast runs on into M's slot"
        );
        assert!(slot_fits('A', at(3.0, 59.0)), "two minutes early");
    }

    #[test]
    fn a_letter_is_the_nearest_station_with_it_on_that_frequency() {
        let s = Stations::builtin();
        // U on 518 kHz is Tallinn in NAVAREA I and others elsewhere
        let v = ask(&s, 518.0, Some('U'), at(3.0, 21.0), "", Some(VILNIUS));
        assert_eq!((name(&v).as_deref(), v.how), (Some("Tallinn"), How::Letter));
        // on 490 kHz the letters are other stations'
        let v = ask(&s, 490.0, Some('U'), at(3.0, 21.0), "", Some(VILNIUS));
        assert_ne!(name(&v).as_deref(), Some("Tallinn"));
        // without a location or a text an ambiguous letter is not guessed
        assert!(
            ask(&s, 518.0, Some('U'), at(3.0, 21.0), "", None)
                .station
                .is_none()
        );
    }

    #[test]
    fn a_name_in_the_text_beats_the_distance() {
        let s = Stations::builtin();
        // J at 01:30: Gislovshammar is near, Varna far, the text Varna's
        let t = "VARNA RADIO NAVWARN 59/26 BLACK SEA. BULGARIA. BURGAS GULF";
        let v = ask(&s, 518.0, Some('J'), at(1.0, 34.0), t, Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Varna Radio"));
        assert!(v.why.contains("named in the text"), "{}", v.why);
        let v = ask(&s, 518.0, Some('J'), at(1.0, 34.0), "", Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Gislovshammar"));
    }

    #[test]
    fn a_far_station_whose_letter_is_read_is_refused_when_the_text_is_elsewhere() {
        let mut s = Stations::builtin();
        // the log of 2026-12-04: FA65 at 00:50; without Tallinn's F (0.5.20)
        // the letter is only the far ones'; the text is about the Baltic
        let all = s.clone();
        s.list.retain(|x| x.name != "Tallinn");
        let t = "030900 UTC DEC\nLATVIAN NAV WARN 029/26\nCENTRAL BALTIC\nLIEPAJA NORTHWARDS.\nFIRING EXERCISE\nIN M2 AREA WITH A RADIUS OF 9 NM FROM CANTER PSN 56-43.00N 020-53.00E\n";
        let v = ask(&all, 518.0, Some('F'), at(0.0, 50.8), t, Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Tallinn"));
        let v = ask(&s, 518.0, Some('F'), at(0.0, 50.8), t, Some(RX));
        assert!(v.station.is_none(), "{:?}", name(&v));
        let a = v.about.unwrap();
        assert_eq!(a.name.as_deref(), Some("CENTRAL BALTIC"));
        assert_eq!(v.letter, Some('F'));
        // the same letter with nothing to tell: the nearer F, Antalya, in
        // reach by night; the Azores are beyond it
        let v = ask(&s, 518.0, Some('F'), at(0.0, 50.8), "", Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Antalya"));
    }

    #[test]
    fn a_letter_misread_is_mended_by_the_slot_and_the_text() {
        let s = Stations::builtin();
        // ELA4 at 02:00: E's slot is 00:40; L's (Arkhangelsk) runs on
        let t = "COASTAL WARNING ARKHANGELSK 44\n66-37.88N 034-21.21E\n66-37.81N 034-21.21E\nANCHORING PROHIBITED;\n";
        let v = ask(&s, 518.0, Some('E'), at(2.0, 0.25), t, Some(RX));
        assert_eq!(
            (name(&v).as_deref(), v.how, v.letter),
            (Some("Arkhangelsk"), How::Text, Some('L'))
        );
        assert!(
            v.why
                .starts_with("the letter read (E) is not the time's, slot L is"),
            "{}",
            v.why
        );
        // LA10: the letter read fits; of the L stations the text is
        // Arkhangelsk's (Rogaland and Pinneberg 490 are elsewhere)
        let v = ask(&s, 518.0, Some('L'), at(2.0, 1.0), t, Some(RX));
        assert_eq!(
            (name(&v).as_deref(), v.how),
            (Some("Arkhangelsk"), How::Letter)
        );
        assert!(v.sure);
    }

    #[test]
    fn an_unreadable_letter_comes_from_the_slot() {
        let s = Stations::builtin();
        // 01:30 UTC is slot J
        let v = ask(&s, 518.0, None, at(1.0, 31.0), "", Some(VILNIUS));
        assert_eq!(v.how, How::Slot);
        assert_eq!(v.station.unwrap().letter, Some('J'));
    }

    #[test]
    fn what_was_found_earlier_today_counts() {
        let s = Stations::builtin();
        let mut r = Recent::default();
        // U: Tallinn and Mondolfo (Italy) are both in reach by night from
        // Hungary; Mondolfo is nearer, but Tallinn was found before
        let loc = Some((47.0, 18.0));
        let q = Query {
            khz: 518.0,
            b1: Some('U'),
            utc: at(3.0, 21.0),
            text: "",
            loc,
        };
        assert_eq!(name(&s.identify(&q, &r)).as_deref(), Some("Mondolfo"));
        r.put(518.0, Some('U'), "Tallinn", at(0.0, 0.0));
        assert_eq!(name(&s.identify(&q, &r)).as_deref(), Some("Tallinn"));
    }

    #[test]
    fn hf_messages_match_the_hf_stations() {
        let s = Stations::builtin();
        let hf: Vec<&Station> = s.all().iter().filter(|x| x.khz > 3000.0).collect();
        assert!(!hf.is_empty());
        let l = hf[0].letter.unwrap();
        let v = ask(&s, 8416.5, Some(l), 0.0, "", Some((hf[0].lat, hf[0].lon)));
        assert_eq!(name(&v), Some(hf[0].name.clone()));
    }

    #[test]
    fn generic_words_do_not_name_a_station() {
        assert!(!named_in("ARKHANGELSK RADIO GALE WARNING", "Cyprus Radio"));
        assert!(named_in("CYPRUS RADIO", "Cyprus Radio"));
        assert!(!named_in("FRANCE", "Niton (for France)"));
        assert!(named_in("AZORES", "Azores (S. Miguel)"));
    }

    #[test]
    fn the_users_file_adds_and_replaces_stations() {
        let dir = std::env::temp_dir().join(format!("dsqrust-navtex-st-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stations")).unwrap();
        std::fs::write(
            Stations::user_path(&dir),
            "name,khz,letter,lat,lon,call,range_nm\nTallinn,518,U,59.45,24.75,ESA,250\nTallinn,518,F,59.45,24.75,ESA,250\nOlympia Radio,0,,37.6,21.5,SVO,\nBroken,518,R,x,1,,\n",
        )
        .unwrap();
        let (s, notes) = Stations::load(&dir);
        assert_eq!(notes.len(), 1, "{notes:?}");
        assert!(notes[0].contains("line 5"));
        assert_eq!(s.len(), 275, "one added, two replaced");
        let v = ask(&s, 518.0, Some('U'), at(3.0, 21.0), "", Some(VILNIUS));
        let t = v.station.unwrap();
        assert!(t.user && (t.lat - 59.45).abs() < 1e-9);
        assert!(s.for_call("SVO").unwrap().user);
        // the user's F: the Baltic text is Tallinn's
        let txt =
            "ESTONIAN NAV WARN 188/26\nGULF OF FINLAND. TALLINN BAY.\n59-35.085N 024-32.698E\n";
        let v = ask(&s, 518.0, Some('F'), at(4.0, 56.3), txt, Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Tallinn"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_sender_named_in_the_text_is_found_however_misread() {
        let s = Stations::builtin();
        let f = |t: &str| s.sender(t).map(|x| x.1);
        assert_eq!(
            f("220040 UTC DEC 26\nMONDOLFO RADIO\nINFORMAZIONE").as_deref(),
            Some("Mondolfo")
        );
        assert_eq!(f("X\nVNNDOLFO RADIO\n").as_deref(), Some("Mondolfo"));
        assert_eq!(
            f("12163* UTCUDEC 26\nIIMNOS RZDIO\n").as_deref(),
            Some("Limnos")
        );
        assert_eq!(
            f("STATHMOS KERKYRA AR.MIN 210/26").as_deref(),
            Some("Kerkyra")
        );
        assert_eq!(
            f("COASTAL WARNING ARKHANGELSK 99").as_deref(),
            Some("Arkhangelsk")
        );
        assert_eq!(f("UKRAICE COASTAL WARNING 57").as_deref(), Some("Odessa"));
        assert_eq!(f("SPLIT RADIN\n").as_deref(), Some("Split (Hvar Is)"));
        // an issuer is not the sender; RADIO alone names nothing
        assert_eq!(f("ESTONIAN NAV WARN 188/26\nGULF OF FINLAND"), None);
        assert_eq!(f("ARKHANGELSK RADIO GALE"), Some("Arkhangelsk".into()));
        assert_eq!(f("NOV RADIO"), None);
        // past the first lines it is not looked for
        assert_eq!(f("A\nB\nC\nD\nE\nF\nMONDOLFO RADIO"), None);
    }

    #[test]
    fn a_named_sender_wins_over_the_letter_and_the_frequency() {
        let s = Stations::builtin();
        // the user's EA65: heard on "518", Mondolfo's E is on 490
        let t =
            "220040 UTC DEC 26\nMONDOLFO RADIO\nINFORMAZIONE AL TRAFFICO\nBOCCHE DI PORTO LIDO\n";
        let v = ask(&s, 518.0, Some('E'), at(0.0, 46.0), t, Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Mondolfo"));
        assert_eq!(v.how, How::Name);
        assert_eq!(v.station.unwrap().khz, 490.0);
        assert!(!v.sure, "not remembered for 518 E");
        assert!(v.why.contains("490"), "{}", v.why);
        // and the place is Venice's Porto, not Portugal's
        assert_eq!(
            v.about.as_ref().and_then(|a| a.name.as_deref()),
            Some("BOCCHE DI PORTO")
        );
        // Limnos under a misread K
        let t = "12163* UTCUDEC 26\nIIMNOS RZDIO\nNJVWALO 2\"0/26\n";
        let v = ask(&s, 518.0, Some('K'), at(21.0, 52.0), t, Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Limnos"));
        assert_eq!(v.letter, Some('L'));
    }

    #[test]
    fn split_and_tallinn_send_in_the_f_slot() {
        let s = Stations::builtin();
        let t = "180051 UTC DEC 26\nSPLIT RADIO\nNAVTEX NR 13\n";
        let v = ask(&s, 490.0, Some('F'), at(0.0, 51.0), t, Some(RX));
        assert_eq!(name(&v).as_deref(), Some("Split (Hvar Is)"));
        assert_eq!(v.how, How::Letter);
        for t in [
            "031433 UTC DEC\nSWEDISH NAV WARN 218/26\nNORTHERN BALTIC. NYNASHAMN.\n",
            "251039 UTC NOV\nPETERSBURG NAV WARN 236/26\nEASTERN GULF OF FINLAND\n",
            "LITHUANIAN NAV WARN 58/26\nBALTIC SEA\n",
            "051528 UTC DEC\nBALTIC SEA MET WARNINGS\nNEAR GALE WARNING\nCENTRAL BALTIC\n",
        ] {
            let v = ask(&s, 518.0, Some('F'), at(4.0, 52.0), t, Some(RX));
            assert_eq!(name(&v).as_deref(), Some("Tallinn"), "{t}");
        }
    }

    #[test]
    fn a_station_far_from_what_the_text_is_about_is_not_taken() {
        // Antalya's F is the only other F: the Baltic is not its waters
        let mut s = Stations::builtin();
        s.list.retain(|x| x.name != "Tallinn");
        let t = "051528 UTC DEC\nBALTIC SEA MET WARNINGS\nNEAR GALE WARNING\nCENTRAL BALTIC\n";
        let v = ask(&s, 518.0, Some('F'), at(4.0, 52.0), t, Some(RX));
        assert_eq!(name(&v), None, "{}", v.why);
    }
}
