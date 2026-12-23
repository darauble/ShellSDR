//! Which station sent a text (ShellSDR 0.4.44, DSQrust 0.4.3): what the
//! text is about, read without a language model, and a score for each
//! station that could have sent it.
//!
//! The text tells where it is about in two ways: the positions written in
//! it (`59-35.1N 024-32.7E`, [`super::positions`]) and the places it names
//! (`GULF OF FINLAND`, `ESTONIAN NAV WARN`, `KANINO-KOLGUEVSKY`), found in a
//! table of sea areas, ports and country words (`data/regions.csv`: name,
//! latitude, longitude, the area's rough radius and whether it is a
//! country's word). A word of six letters
//! or more may differ from the table's by one letter (the text is often
//! garbled); shorter words must match.
//!
//! A station is scored ([`score`]) by
//!
//! - where the text is about: a station warns of its own waters, so the
//!   median distance from it to the positions (those that agree) and to
//!   the places (weighed half beside positions) is compared with its range;
//! - how far it is from the receiver: by day a medium wave station is
//!   heard to about twice its range, by night (the middle of the path in
//!   the dark) to about 3500 km; HF is heard anywhere;
//! - its name in the text;
//! - whether it is in service (the ITU list's status);
//! - whether the same letter (NAVTEX) or frequency (RTTY) was found to be
//!   this station earlier the same day ([`Recent`]).
//!
//! The caller (`navtex::stations`, `rtty::stations`) chooses the stations
//! that could have sent it and keeps the best one only when its score is
//! good enough; otherwise the sender is unknown and [`Evidence::about`]
//! still tells what the text is about.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::positions::{self, LatLon};

/// The built-in places: `name,lat,lon,km,kind` (`place`, `country`).
const REGIONS: &str = include_str!("data/regions.csv");

/// A nautical mile, km.
pub const NM_KM: f64 = 1.852;

/// The longest text read for places (an RTTY press bulletin runs to tens
/// of thousands of characters; what it is about is in its first part).
const READ_MAX: usize = 8000;

/// Great circle distance, km.
pub fn km(a: LatLon, b: LatLon) -> f64 {
    let (la1, lo1, la2, lo2) = (
        a.0.to_radians(),
        a.1.to_radians(),
        b.0.to_radians(),
        b.1.to_radians(),
    );
    let h = ((la2 - la1) / 2.0).sin().powi(2)
        + la1.cos() * la2.cos() * ((lo2 - lo1) / 2.0).sin().powi(2);
    2.0 * 6371.0 * h.sqrt().min(1.0).asin()
}

fn to_vec(p: LatLon) -> [f64; 3] {
    let (la, lo) = (p.0.to_radians(), p.1.to_radians());
    [la.cos() * lo.cos(), la.cos() * lo.sin(), la.sin()]
}

fn from_vec(v: [f64; 3]) -> LatLon {
    (
        v[2].atan2(v[0].hypot(v[1])).to_degrees(),
        v[1].atan2(v[0]).to_degrees(),
    )
}

/// The middle of points on the sphere (their mean direction).
pub fn centre(points: &[LatLon]) -> Option<LatLon> {
    if points.is_empty() {
        return None;
    }
    let mut s = [0.0; 3];
    for p in points {
        let v = to_vec(*p);
        for i in 0..3 {
            s[i] += v[i];
        }
    }
    (s[0].hypot(s[1]).hypot(s[2]) > 1e-9).then(|| from_vec(s))
}

/// The sun's elevation (degrees) at `p` at `utc` (s), to a degree or so.
pub fn sun_elevation(p: LatLon, utc: f64) -> f64 {
    let n = utc / 86_400.0 - 10_957.5; // days from J2000
    let l = (280.46 + 0.985_647_4 * n).to_radians();
    let g = (357.528 + 0.985_600_3 * n).to_radians();
    let lambda = l + (1.915 * g.sin() + 0.020 * (2.0 * g).sin()).to_radians();
    let dec = (23.439_f64.to_radians().sin() * lambda.sin()).asin();
    let hours = utc.rem_euclid(86_400.0) / 3600.0;
    let sub_lon = -15.0 * (hours - 12.0);
    let (la, ha) = (p.0.to_radians(), (p.1 - sub_lon).to_radians());
    (la.sin() * dec.sin() + la.cos() * dec.cos() * ha.cos())
        .asin()
        .to_degrees()
}

/// Whether the middle of the path from `a` to `b` is dark at `utc`.
pub fn path_dark(a: LatLon, b: LatLon, utc: f64) -> bool {
    centre(&[a, b]).is_some_and(|m| sun_elevation(m, utc) < -6.0)
}

/// Edit distance (Levenshtein).
pub fn levenshtein(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, &cb) in b.iter().enumerate() {
            let sub = prev[j] + usize::from(ca != cb);
            cur[j + 1] = sub.min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// Whether a word of the text is the table's word: the same, or, both of
/// six letters or more, one letter apart.
pub fn word_is(text_word: &str, key: &str) -> bool {
    text_word == key
        || (text_word.len() >= 6
            && key.len() >= 6
            && text_word.len().abs_diff(key.len()) <= 1
            && levenshtein(text_word, key) <= 1)
}

/// The upper case words of a text (letters only; `KANINO-KOLGUEVSKY` is two).
pub fn words(text: &str) -> Vec<String> {
    let mut end = text.len().min(READ_MAX);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end]
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_uppercase)
        .collect()
}

/// A place of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    /// As the table writes it (`GULF OF FINLAND`).
    pub name: String,
    pub pos: LatLon,
    /// The area's rough radius (km).
    pub km: f64,
    /// A country's name or word (`ESTONIAN`): too wide to say where.
    pub country: bool,
}

/// The table of places, by first word.
pub struct Gazetteer {
    places: Vec<(Vec<String>, Place)>,
    by_first: HashMap<String, Vec<usize>>,
    /// First words of six letters or more (for a garbled word).
    long_first: Vec<(String, Vec<usize>)>,
}

impl Gazetteer {
    fn parse(text: &str) -> Self {
        let mut places = Vec::new();
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split(',').map(str::trim).collect();
            let [name, lat, lon, r, kind] = f[..] else {
                continue;
            };
            let (Ok(lat), Ok(lon), Ok(r)) = (lat.parse(), lon.parse(), r.parse()) else {
                continue;
            };
            let w = words(name);
            if w.is_empty() {
                continue;
            }
            places.push((
                w,
                Place {
                    name: name.to_ascii_uppercase(),
                    pos: (lat, lon),
                    km: r,
                    country: kind == "country",
                },
            ));
        }
        let mut by_first: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, (w, _)) in places.iter().enumerate() {
            by_first.entry(w[0].clone()).or_default().push(i);
        }
        let long_first = by_first
            .iter()
            .filter(|(k, _)| k.len() >= 6)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        Self {
            places,
            by_first,
            long_first,
        }
    }

    /// The built-in table.
    pub fn builtin() -> &'static Gazetteer {
        static G: OnceLock<Gazetteer> = OnceLock::new();
        G.get_or_init(|| Self::parse(REGIONS))
    }

    pub fn len(&self) -> usize {
        self.places.len()
    }

    pub fn is_empty(&self) -> bool {
        self.places.is_empty()
    }

    /// The places named in `text`, each once, in order; where names
    /// overlap the longest is taken (`GERMAN BIGHT`, not `GERMAN`).
    pub fn find(&self, text: &str) -> Vec<&Place> {
        let w = words(text);
        let mut out: Vec<&Place> = Vec::new();
        let mut i = 0;
        while i < w.len() {
            let mut cands: Vec<usize> = self.by_first.get(&w[i]).cloned().unwrap_or_default();
            if cands.is_empty() && w[i].len() >= 6 {
                for (k, v) in &self.long_first {
                    if word_is(&w[i], k) {
                        cands.extend(v);
                    }
                }
            }
            let best = cands
                .into_iter()
                .filter(|&c| {
                    let key = &self.places[c].0;
                    key.len() <= w.len() - i && key.iter().zip(&w[i..]).all(|(k, t)| word_is(t, k))
                })
                .max_by_key(|&c| self.places[c].0.len());
            match best {
                Some(c) => {
                    let p = &self.places[c].1;
                    if !out.iter().any(|q| q.name == p.name) {
                        out.push(p);
                    }
                    i += self.places[c].0.len();
                }
                None => i += 1,
            }
        }
        out
    }
}

/// What a text is about.
#[derive(Debug, Clone, PartialEq)]
pub struct About {
    /// The middle of its positions, else of its places.
    pub pos: LatLon,
    /// The place nearest to that (`GULF OF FINLAND`), when one is near.
    pub name: Option<String>,
}

/// How far a position may be from the others' middle and still be
/// believed (km).
const AGREE_KM: f64 = 1000.0;

/// How far a position may be from every place named and still be
/// believed (km).
const PLACE_KM: f64 = 1500.0;

/// The positions that agree: those within [`AGREE_KM`] of the one nearest
/// to all the others (a garbled `6-37.88N` among `66-37.88N`s is left
/// out). With fewer than three, all are kept.
fn agreeing(p: Vec<LatLon>) -> Vec<LatLon> {
    if p.len() < 3 {
        return p;
    }
    let total = |a: &LatLon| p.iter().map(|b| km(*a, *b)).sum::<f64>();
    let Some(mid) = p
        .iter()
        .min_by(|a, b| total(a).total_cmp(&total(b)))
        .copied()
    else {
        return p;
    };
    p.into_iter().filter(|x| km(*x, mid) <= AGREE_KM).collect()
}

/// What a text tells of where it is about.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Evidence {
    pub positions: Vec<LatLon>,
    pub places: Vec<Place>,
}

impl Evidence {
    pub fn read(text: &str) -> Self {
        let mut end = text.len().min(READ_MAX);
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        let places: Vec<Place> = Gazetteer::builtin()
            .find(text)
            .into_iter()
            .cloned()
            .collect();
        let mut positions = agreeing(positions::positions(&text[..end]));
        // a name is harder to garble into another than a number: positions
        // far from every place named are left out
        if !places.is_empty() {
            positions.retain(|p| places.iter().any(|q| km(*p, q.pos) - q.km <= PLACE_KM));
        }
        Self { positions, places }
    }

    pub fn is_empty(&self) -> bool {
        self.positions.is_empty() && self.places.is_empty()
    }

    /// Where the text is about, when it tells.
    pub fn about(&self) -> Option<About> {
        let pos = centre(&self.positions)
            .or_else(|| centre(&self.places.iter().map(|p| p.pos).collect::<Vec<_>>()))?;
        // as a line stores it
        let pos = ((pos.0 * 1e4).round() / 1e4, (pos.1 * 1e4).round() / 1e4);
        // the named place it is in (the smallest; a country's word last),
        // else the nearest of the table
        let inside = self
            .places
            .iter()
            .filter(|p| km(p.pos, pos) <= p.km)
            .min_by(|a, b| {
                (a.country, a.km)
                    .partial_cmp(&(b.country, b.km))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        let name = inside
            .or_else(|| {
                Gazetteer::builtin()
                    .places
                    .iter()
                    .map(|(_, p)| p)
                    .filter(|p| !p.country && km(p.pos, pos) <= p.km.max(100.0))
                    .min_by(|a, b| {
                        (km(a.pos, pos) / a.km.max(1.0))
                            .total_cmp(&(km(b.pos, pos) / b.km.max(1.0)))
                    })
            })
            .map(|p| p.name.clone());
        Some(About { pos, name })
    }
}

/// What is known of a station that could have sent the text.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub pos: LatLon,
    /// Its range (km): the ITU list's, else a default for the band.
    pub range_km: f64,
    /// Heard on HF (anywhere, day or night).
    pub hf: bool,
    /// Its name is in the text.
    pub named: bool,
    /// Not in service (the ITU list: planned, not operational, on trial).
    pub out_of_service: bool,
    /// The same letter or frequency was this station earlier today.
    pub remembered: bool,
    /// A start (0 for the letter as read; less for a letter assumed).
    pub base: f64,
}

/// A station's score and why.
#[derive(Debug, Clone, PartialEq)]
pub struct Scored {
    pub score: f64,
    /// Each part that counted, for the detail (`positions 140 km away`).
    pub why: Vec<String>,
    /// The text's places or positions were weighed.
    pub by_text: bool,
    /// What the text is about is more than [`FAR`] ranges from it, and it
    /// is neither named nor remembered: not its waters (0.5.20).
    pub far: bool,
}

/// How many of a station's ranges what a text is about may be from it.
pub const FAR: f64 = 2.5;

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    let n = v.len();
    Some(if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    })
}

/// The points for a median distance `m` from the station to what the
/// text is about: 3 within one and a half ranges, then 5 less for each
/// one and a half ranges more, down to -5.
fn area_points(m: f64, range_km: f64) -> f64 {
    let x = m / (1.5 * range_km);
    if x <= 1.0 {
        3.0
    } else {
        (3.0 - 5.0 * (x - 1.0)).max(-5.0)
    }
}

/// `the text's positions 140 km from it`, `... near it`.
fn how_far(what: &str, m: f64) -> String {
    if m < 50.0 {
        format!("{what} near it")
    } else {
        format!("{what} {m:.0} km from it")
    }
}

/// Score a station for a text with `ev`, received at `rx` at `utc`.
pub fn score(c: &Candidate, ev: &Evidence, rx: Option<LatLon>, utc: f64) -> Scored {
    let mut s = c.base;
    let mut why = Vec::new();
    let mut by_text = false;
    if c.named {
        s += 4.0;
        why.push("named in the text".to_string());
    }
    let mut area = 0.0;
    // the positions tell where, else the places named
    let mut away: Option<f64> = None;
    if let Some(m) = median(ev.positions.iter().map(|p| km(c.pos, *p)).collect()) {
        area += area_points(m, c.range_km);
        why.push(how_far("the text's positions", m));
        by_text = true;
        away = Some(m);
    }
    if let Some(m) = median(
        ev.places
            .iter()
            .map(|p| (km(c.pos, p.pos) - p.km).max(0.0))
            .collect(),
    ) {
        away = away.or(Some(m));
        // the places weigh less beside positions
        let w = if ev.positions.is_empty() { 1.0 } else { 0.5 };
        area += w * area_points(m, c.range_km);
        why.push(how_far("the places named", m));
        by_text = true;
    }
    s += area.min(4.5);
    if let Some(rx) = rx {
        let d = km(rx, c.pos);
        let dark = path_dark(rx, c.pos, utc);
        let reach = if c.hf {
            12_000.0
        } else if dark {
            (2.0 * c.range_km).max(3500.0)
        } else {
            2.0 * c.range_km
        };
        // nearer is likelier, a little; beyond the reach, much less
        s -= 0.3 * d / 1000.0;
        if d > reach {
            s -= (2.0 * (d - reach) / 1000.0).min(6.0);
            why.push(format!(
                "{d:.0} km from you, beyond its reach {}",
                if c.hf {
                    "on HF"
                } else if dark {
                    "by night"
                } else {
                    "by day"
                }
            ));
        }
    }
    if c.out_of_service {
        s -= 1.5;
        why.push("not in service (ITU list)".to_string());
    }
    if c.remembered {
        s += 2.0;
        why.push("so found earlier today".to_string());
    }
    let far = !c.named && !c.remembered && away.is_some_and(|m| m > FAR * c.range_km);
    Scored {
        score: s,
        why,
        by_text,
        far,
    }
}

/// The lowest score a station is taken with.
pub const ACCEPT: f64 = -3.0;
/// The score, and the lead over the next, for a station to be remembered
/// for its letter or frequency.
pub const SURE: f64 = 2.0;

/// What was found earlier the same day: a key (a NAVTEX letter on a
/// frequency, an RTTY frequency) and the station, with when.
#[derive(Debug, Clone, Default)]
pub struct Recent {
    map: HashMap<(u64, char), (String, f64)>,
}

/// How long a station found is remembered for its key (s).
const REMEMBER_S: f64 = 18.0 * 3600.0;

impl Recent {
    fn key(khz: f64, letter: Option<char>) -> (u64, char) {
        ((khz * 10.0).round() as u64, letter.unwrap_or('-'))
    }

    /// The station found for the key before `utc`, when recent.
    pub fn get(&self, khz: f64, letter: Option<char>, utc: f64) -> Option<&str> {
        self.map
            .get(&Self::key(khz, letter))
            .filter(|(_, t)| *t <= utc + 60.0 && utc - *t <= REMEMBER_S)
            .map(|(n, _)| n.as_str())
    }

    pub fn put(&mut self, khz: f64, letter: Option<char>, name: &str, utc: f64) {
        self.map
            .insert(Self::key(khz, letter), (name.to_string(), utc));
    }

    pub fn clear(&mut self) {
        self.map.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VILNIUS: LatLon = (54.687, 25.28);
    /// 2026-12-04 00:50 UTC.
    const NIGHT: f64 = 1_796_345_400.0;
    /// 2026-12-04 11:00 UTC.
    const NOON: f64 = 1_796_382_000.0;

    #[test]
    fn places_are_found_garbled_and_longest_first() {
        let g = Gazetteer::builtin();
        assert!(g.len() > 300);
        let names = |t: &str| {
            g.find(t)
                .into_iter()
                .map(|p| p.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names("PETERSBQRG NAV WARN 244\nEASTERN GULF OF FINLAND."),
            ["PETERSBURG", "GULF OF FINLAND"]
        );
        assert_eq!(
            names("04 DEC KANINO-KOLGUEVSKY REGION CHESHSKY BAY"),
            ["KANINO", "KOLGUEVSKY", "CHESHSKY"]
        );
        assert_eq!(
            names("GERMAN BIGHT AND GERMAN COAST"),
            ["GERMAN BIGHT", "GERMAN"]
        );
        assert_eq!(
            names("ESTNIAN NAV WARN 188"),
            ["ESTONIAN"],
            "one letter lost"
        );
        assert!(
            names("PORTS ARE OPEN, RIGS TO SOLE").is_empty(),
            "short words must match"
        );
    }

    #[test]
    fn what_a_text_is_about() {
        let e = Evidence::read(
            "ESTONIAN NAV WARN 188/26\nGULF OF FINLAND. TALLINN BAY.\n59-35.085N 024-32.698E\n59-33.991N 024-33.825E\n",
        );
        assert_eq!(e.positions.len(), 2);
        let a = e.about().unwrap();
        assert!(
            (a.pos.0 - 59.57).abs() < 0.05 && (a.pos.1 - 24.55).abs() < 0.05,
            "{a:?}"
        );
        assert_eq!(a.name.as_deref(), Some("TALLINN BAY"));
        assert!(Evidence::read("NOTHING HERE").about().is_none());
        // a garbled latitude is left out
        let e = Evidence::read("66-37.88N 034-21.21E\n6-37.88N 034-21.21E\n66-37.81N 034-20.79E\n");
        assert_eq!(e.positions.len(), 2, "{:?}", e.positions);
        // two that disagree: the one near the places named stays
        let e = Evidence::read(
            "COASTAL WARNING ARKHANGELSK 44\n6-37.88N 034-21.21E\n66-37.81N 034-21.21E\n",
        );
        assert_eq!(e.positions, [(66.630_167, 34.3535)]);
    }

    #[test]
    fn the_sun_sets_on_the_path() {
        assert!(sun_elevation(VILNIUS, NOON) > 0.0);
        assert!(sun_elevation(VILNIUS, NIGHT) < -30.0);
        assert!(path_dark(VILNIUS, (38.5, -28.6), NIGHT));
        assert!(!path_dark(VILNIUS, (59.5, 24.5), NOON));
    }

    fn cand(pos: LatLon, range_nm: f64) -> Candidate {
        Candidate {
            pos,
            range_km: range_nm * NM_KM,
            hf: false,
            named: false,
            out_of_service: false,
            remembered: false,
            base: 0.0,
        }
    }

    #[test]
    fn a_far_station_and_a_text_about_other_waters_score_low() {
        let ev = Evidence::read(
            "LATVIAN NAV WARN 029/26\nCENTRAL BALTIC\nLIEPAJA NORTHWARDS.\nCENTER PSN 56-43.00N 020-53.00E\n",
        );
        let azores = score(&cand((37.81, -25.55), 300.0), &ev, Some(VILNIUS), NIGHT);
        let tallinn = score(&cand((59.46, 24.36), 250.0), &ev, Some(VILNIUS), NIGHT);
        assert!(azores.score < ACCEPT, "{azores:?}");
        assert!(tallinn.score > SURE, "{tallinn:?}");
        assert!(
            azores
                .why
                .iter()
                .any(|w| w.contains("beyond its reach by night"))
        );
        // by day a medium wave station is heard less far
        let gisl = cand((55.49, 14.31), 300.0);
        let none = Evidence::default();
        let day = score(&gisl, &none, Some((40.0, 25.0)), NOON).score;
        let night = score(&gisl, &none, Some((40.0, 25.0)), NIGHT).score;
        assert!(day < night - 1.0, "{day} {night}");
    }

    #[test]
    fn the_name_service_and_memory_count() {
        let ev = Evidence::default();
        let mut c = cand((59.46, 24.36), 250.0);
        let plain = score(&c, &ev, None, NOON).score;
        c.named = true;
        assert_eq!(score(&c, &ev, None, NOON).score, plain + 4.0);
        c.named = false;
        c.out_of_service = true;
        assert_eq!(score(&c, &ev, None, NOON).score, plain - 1.5);
        c.out_of_service = false;
        c.remembered = true;
        assert_eq!(score(&c, &ev, None, NOON).score, plain + 2.0);
    }

    #[test]
    fn a_station_is_remembered_for_its_key_for_the_day() {
        let mut r = Recent::default();
        r.put(518.0, Some('F'), "Tallinn", NIGHT);
        assert_eq!(r.get(518.0, Some('F'), NIGHT + 3600.0), Some("Tallinn"));
        assert_eq!(r.get(490.0, Some('F'), NIGHT + 3600.0), None);
        assert_eq!(
            r.get(518.0, Some('F'), NIGHT + 20.0 * 3600.0),
            None,
            "too old"
        );
        assert_eq!(r.get(518.0, Some('F'), NIGHT - 3600.0), None, "not yet");
    }
}
