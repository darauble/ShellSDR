//! A station's details as `Key: value` lines (spec 54.11): what the
//! schedule's lines and the README say about it, spelled out.

use super::readme::{Readme, Site};
use super::schedule::{Entry, OnAir, Schedule, Slot};
use super::tuning::Tuning;
use super::{DAY_NAMES, Days};
use crate::bookmarks::model::UtcNow;
use crate::vfo::model::Mode;

/// One detail: a key and its value; an empty key continues the value
/// above (a list of slots, sites).
pub type Detail = (String, String);

/// What the station is: its special "language" from the README (`-CW`
/// Morse Station, `-TY` Teletype..., `-TS` Time Signal...), a fax or a
/// VOLMET by its name, utility voice in USB / LSB, else a broadcast.
pub fn station_type(s: &Schedule, e: &Entry, readme: Option<&Readme>) -> String {
    let special: Vec<String> = distinct(e.slots.iter().map(|sl| s.s(sl.lang)))
        .into_iter()
        .filter(|l| l.starts_with('-'))
        .map(|l| {
            readme
                .and_then(|r| r.languages.get(l))
                .cloned()
                .unwrap_or_else(|| l.to_string())
        })
        .collect();
    if !special.is_empty() {
        return special.join(", ");
    }
    let name = s.s(e.station).to_ascii_lowercase();
    let word = |w: &str| {
        name.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|x| x == w)
    };
    if word("fax") || word("wefax") || word("meteofax") {
        return "Weather fax".into();
    }
    if word("volmet") {
        return "VOLMET (aviation weather, voice)".into();
    }
    if word("navtex") {
        return "NAVTEX (maritime safety, SITOR-B)".into();
    }
    match e.tuning {
        Tuning::Voice(m @ (Mode::Usb | Mode::Lsb)) => format!("Utility voice ({})", m.label()),
        Tuning::Hfdl => "HFDL ground station".into(),
        Tuning::Rtty => "Teletype (RTTY)".into(),
        Tuning::Drm => "Digital broadcast (DRM)".into(),
        Tuning::Ale => "2G ALE channel".into(),
        _ => "Broadcast".into(),
    }
}

/// The special Days words, as the README explains them (`irr`
/// Irregular operation, `1.Sa` First Saturday of the month...).
pub fn days_note(word: &str) -> String {
    let w = word.trim();
    let fixed = match w {
        "irr" => Some("Irregular operation"),
        "alt" => Some("Alternative frequency, not usually in use"),
        "harm" => Some("Harmonic signal (a multiple of the fundamental)"),
        "imod" => Some("Intermodulation signal"),
        "Haj" => Some("Special broadcast for the Haj"),
        "Ram" => Some("Ramadan special schedule"),
        "tent" => Some("Tentative: please check and report"),
        "test" => Some("Test operation, may cease at any time"),
        _ => None,
    };
    if let Some(f) = fixed {
        return f.into();
    }
    let day = |d: &str| {
        let full = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        DAY_NAMES.iter().position(|n| *n == d).map(|i| full[i])
    };
    if let Some(rest) = w.strip_prefix("alt")
        && let Some(d) = day(rest)
    {
        return format!("Alternating {d}s");
    }
    // `1.Sa`: the first Saturday of the month
    if let Some((n, d)) = w.split_once('.')
        && let (Ok(n), Some(d)) = (n.parse::<u8>(), day(d))
    {
        return format!("{} {d} of the month", ordinal(n));
    }
    // `Last7`: the last Sunday (7) of the month
    if let Some(d) = w.strip_prefix("Last").and_then(|d| d.parse::<usize>().ok())
        && (1..=7).contains(&d)
    {
        return format!("Last {} of the month", day(DAY_NAMES[d % 7]).unwrap_or(""));
    }
    // `15Sep`: one date
    let digits: String = w.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !digits.is_empty()
        && w.len() > digits.len()
        && w[digits.len()..].chars().all(|c| c.is_ascii_alphabetic())
    {
        return format!("Only on {} {}", digits, &w[digits.len()..]);
    }
    format!("Days: {w}")
}

fn ordinal(n: u8) -> String {
    match n {
        1 => "First".into(),
        2 => "Second".into(),
        3 => "Third".into(),
        4 => "Fourth".into(),
        n => format!("{n}th"),
    }
}

/// `55°02'N 23°48'E`.
pub fn coord_label(lat: f64, lon: f64) -> String {
    let dm = |v: f64| {
        let a = v.abs();
        let mut d = a.trunc() as u32;
        let mut m = ((a - a.trunc()) * 60.0).round() as u32;
        if m == 60 {
            d += 1;
            m = 0;
        }
        (d, m)
    };
    let (ad, am) = dm(lat);
    let (od, om) = dm(lon);
    format!(
        "{ad}°{am:02}'{} {od}°{om:02}'{}",
        if lat < 0.0 { 'S' } else { 'N' },
        if lon < 0.0 { 'W' } else { 'E' }
    )
}

/// The initial great-circle bearing from `a` to `b`, degrees 0..360.
pub fn bearing_deg(a: (f64, f64), b: (f64, f64)) -> f64 {
    let (la1, lo1) = (a.0.to_radians(), a.1.to_radians());
    let (la2, lo2) = (b.0.to_radians(), b.1.to_radians());
    let d = lo2 - lo1;
    let y = d.sin() * la2.cos();
    let x = la1.cos() * la2.sin() - la1.sin() * la2.cos() * d.cos();
    (y.atan2(x).to_degrees() + 360.0) % 360.0
}

/// `NE` of 16 compass points.
pub fn compass(deg: f64) -> &'static str {
    const P: [&str; 16] = [
        "N", "NNE", "NE", "ENE", "E", "ESE", "SE", "SSE", "S", "SSW", "SW", "WSW", "W", "WNW",
        "NW", "NNW",
    ];
    P[((deg / 22.5).round() as usize) % 16]
}

/// `HHMM` UTC as local time `offset_min` from it.
fn local_hhmm(hhmm: u16, offset_min: i32) -> String {
    let m = (i32::from(hhmm / 100) * 60 + i32::from(hhmm % 100) + offset_min).rem_euclid(1440);
    format!("{:02}{:02}", m / 60, m % 60)
}

/// `UTC+2`, `UTC-3:30`, `UTC`.
pub fn utc_label(offset_min: i32) -> String {
    if offset_min == 0 {
        return "UTC".into();
    }
    let sign = if offset_min < 0 { '-' } else { '+' };
    let a = offset_min.abs();
    if a % 60 == 0 {
        format!("UTC{sign}{}", a / 60)
    } else {
        format!("UTC{sign}{}:{:02}", a / 60, a % 60)
    }
}

/// Whether `sl` airs on weekday `wd` (0 = Sunday); a special day may.
fn airs_on(sl: &Slot, wd: u8) -> bool {
    match sl.days {
        Days::Daily | Days::Other(_) => true,
        Days::Mask(m) => m & (1 << (wd % 7)) != 0,
    }
}

/// The next slot start after `now` within a week: (start `HHMM`, minutes
/// until it).
pub fn next_start(e: &Entry, now: UtcNow) -> Option<(u16, u32)> {
    let mins = |hhmm: u16| u32::from(hhmm / 100) * 60 + u32::from(hhmm % 100);
    let n = mins(now.hhmm);
    e.slots
        .iter()
        .filter(|sl| sl.start < 2400)
        .flat_map(|sl| {
            (0..8u32).filter_map(move |k| {
                let at = k * 1440 + mins(sl.start);
                (at > n && airs_on(sl, now.weekday.wrapping_add(k as u8) % 7))
                    .then(|| (sl.start, at - n))
            })
        })
        .min_by_key(|x| x.1)
}

fn duration(m: u32) -> String {
    match (m / 1440, m % 1440 / 60, m % 60) {
        (0, 0, m) => format!("{m} min"),
        (0, h, 0) => format!("{h} h"),
        (0, h, m) => format!("{h} h {m} min"),
        (d, h, _) => format!("{d} d {h} h"),
    }
}

fn distinct<'a>(it: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    for x in it {
        if !x.is_empty() && !out.contains(&x) {
            out.push(x);
        }
    }
    out
}

/// A README language without its speakers and dialect notes: `Amoy: S
/// China (25m), ...` is `Amoy`, `Arabic (300m)` is `Arabic`.
pub fn short_language(name: &str) -> &str {
    let end = name.find([':', ';', '(']).unwrap_or(name.len());
    let s = name[..end].trim();
    if s.is_empty() { name.trim() } else { s }
}

/// `Name (code)`, or the code alone when the README lacks it.
fn named(code: &str, name: Option<&String>) -> String {
    match name {
        Some(n) => format!("{n} ({code})"),
        None => code.to_string(),
    }
}

/// Every detail of `e`, in order: name, frequency, type, mode, country, on
/// air, times, languages, targets, sites, distance, notes, the schedule,
/// then each slot when there are several.
pub fn details(
    s: &Schedule,
    e: &Entry,
    readme: Option<&Readme>,
    location: Option<(f64, f64)>,
    now: UtcNow,
    offset_min: i32,
) -> Vec<Detail> {
    let mut out: Vec<Detail> = Vec::new();
    let mut put = |k: &str, v: String| out.push((k.to_string(), v));
    let plural = |k: &str, n: usize| {
        if n > 1 {
            format!("{k}s")
        } else {
            k.to_string()
        }
    };

    put("Name", s.s(e.station).to_string());
    let hz = (e.khz * 1000.0).round() as u64;
    put(
        "Frequency",
        format!(
            "{} kHz ({:.0} m)",
            crate::ui::bookmark_view::khz_label(hz),
            299_792.458 / e.khz
        ),
    );
    put("Type", station_type(s, e, readme));
    put("Mode", e.tuning.label().to_string());
    let itu = s.s(e.itu);
    put(
        "Country",
        named(itu, readme.and_then(|r| r.countries.get(itu))),
    );

    let air = s.on_air(e, now);
    let on_air = match air {
        OnAir::Yes => {
            let w = e
                .slots
                .iter()
                .find(|sl| s.slot_on_air(sl, now) == OnAir::Yes)
                .map(|sl| format!(" ({:04}-{:04})", sl.start, sl.end))
                .unwrap_or_default();
            format!("Yes, now{w}")
        }
        OnAir::Maybe => "Maybe (irregular or special days)".into(),
        OnAir::No => match next_start(e, now) {
            Some((at, m)) => format!(
                "No; next at {at:04} UTC ({} local), in {}",
                local_hhmm(at, offset_min),
                duration(m)
            ),
            None => "No".into(),
        },
    };
    put("On air", on_air);

    let windows = s.windows(e);
    let slots = plural("Time slot", windows.len());
    put(&format!("{slots} UTC"), s.times_at(e, 0));
    put(
        &format!("{slots} Local"),
        format!("{} ({})", s.times_at(e, offset_min), utc_label(offset_min)),
    );

    let langs = distinct(e.slots.iter().map(|sl| s.s(sl.lang)));
    let lang_names: Vec<String> = langs
        .iter()
        .filter(|l| !l.starts_with('-'))
        .map(|l| {
            let n = readme
                .and_then(|r| r.languages.get(*l))
                .map(|n| short_language(n).to_string());
            named(l, n.as_ref())
        })
        .collect();
    if !lang_names.is_empty() {
        put(&plural("Language", lang_names.len()), lang_names.join(", "));
    }
    let targets = distinct(e.slots.iter().map(|sl| s.s(sl.target)));
    if !targets.is_empty() {
        put(
            &plural("Target", targets.len()),
            targets
                .iter()
                .map(|t| {
                    named(
                        t,
                        readme.and_then(|r| r.targets.get(*t).or_else(|| r.countries.get(*t))),
                    )
                })
                .collect::<Vec<_>>()
                .join(", "),
        );
    }

    // the sites, each once; their distances and bearings from here
    let mut sites: Vec<&Site> = Vec::new();
    let mut unknown: Vec<&str> = Vec::new();
    for sl in &e.slots {
        match readme.and_then(|r| s.site(e, sl, r)) {
            Some(x) if !sites.iter().any(|y| std::ptr::eq(*y, x)) => sites.push(x),
            Some(_) => {}
            None => {
                let c = s.s(sl.site);
                if !c.is_empty() && !unknown.contains(&c) {
                    unknown.push(c);
                }
            }
        }
    }
    let key = plural("Location", sites.len() + unknown.len());
    let mut first = true;
    for x in &sites {
        let country = x_country(readme, x)
            .map(|c| format!(", {c}"))
            .unwrap_or_default();
        put(
            if first { &key } else { "" },
            format!("{}{country}, {}", x.name, coord_label(x.lat, x.lon)),
        );
        first = false;
    }
    for c in &unknown {
        put(
            if first { &key } else { "" },
            format!("site {c} (not in the README)"),
        );
        first = false;
    }
    if sites.is_empty() && unknown.is_empty() {
        put(&key, "the home country (no site in the README)".into());
    }
    match location {
        Some(loc) if !sites.is_empty() => {
            for (k, x) in sites.iter().enumerate() {
                let km = crate::dsc::geo::distance_km(loc.0, loc.1, x.lat, x.lon);
                let b = bearing_deg(loc, (x.lat, x.lon));
                let from = if sites.len() > 1 {
                    format!(" to {}", x.name)
                } else {
                    String::new()
                };
                put(
                    if k == 0 { "Distance" } else { "" },
                    format!("{km:.0} km, bearing {b:.0}° {}{from}", compass(b)),
                );
            }
        }
        Some(_) => put("Distance", "unknown (no site coordinates)".into()),
        None => put(
            "Distance",
            "set your location (DSC, HFDL or NAVTEX settings)".into(),
        ),
    }

    let notes: Vec<String> = distinct(e.slots.iter().filter_map(|sl| match sl.days {
        Days::Other(w) => Some(s.s(w)),
        _ => None,
    }))
    .into_iter()
    .map(|w| format!("{w}: {}", days_note(w)))
    .collect();
    for (k, n) in notes.iter().enumerate() {
        put(if k == 0 { "Notes" } else { "" }, n.clone());
    }

    let h = &s.header;
    if !h.season.is_empty() {
        let valid = if h.valid.is_empty() {
            String::new()
        } else {
            format!(", valid {}", h.valid)
        };
        put("Schedule", format!("EiBi {}{valid}", h.season));
    }

    if e.slots.len() > 1 {
        put("", String::new());
        for (k, sl) in e.slots.iter().enumerate() {
            let days = s.days_text(sl.days);
            let lang = s.s(sl.lang);
            let lang = readme
                .and_then(|r| r.languages.get(lang))
                .map_or(lang.to_string(), |n| short_language(n).to_string());
            // the site only when the slots have several
            let site = readme
                .filter(|_| sites.len() > 1)
                .and_then(|r| s.site(e, sl, r))
                .map(|x| format!(", from {}", x.name))
                .unwrap_or_default();
            let mark = match s.slot_on_air(sl, now) {
                OnAir::Yes => "● ",
                OnAir::Maybe => "? ",
                OnAir::No => "",
            };
            put(
                if k == 0 { "Slots" } else { "" },
                format!(
                    "{mark}{:04}-{:04}{}{} {lang} > {}{site}",
                    sl.start,
                    sl.end,
                    if days.is_empty() { "" } else { " " },
                    days,
                    s.s(sl.target)
                ),
            );
        }
    }
    out
}

/// The country a site lies in, by the README (a site abroad: `/BEN-p`).
fn x_country<'r>(readme: Option<&'r Readme>, site: &Site) -> Option<&'r String> {
    let r = readme?;
    let (code, _) = r
        .sites
        .iter()
        .find(|(_, v)| v.iter().any(|y| std::ptr::eq(y, site)))?;
    r.countries.get(code)
}

/// The details as text lines, the values lined up after the longest key
/// and wrapped to `width`.
pub fn lines(details: &[Detail], width: usize) -> Vec<(String, bool)> {
    let kw = details
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0)
        + 2;
    let vw = width.saturating_sub(kw).max(10);
    let mut out = Vec::new();
    for (k, v) in details {
        let mut first = true;
        for chunk in wrap(v, vw) {
            let key = if first && !k.is_empty() {
                format!("{k}:")
            } else {
                String::new()
            };
            out.push((format!("{key:<kw$}{chunk}"), first && !k.is_empty()));
            first = false;
        }
        if v.is_empty() {
            out.push((String::new(), false));
        }
    }
    out
}

fn wrap(s: &str, w: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for word in s.split(' ') {
        let need = cur.chars().count() + usize::from(!cur.is_empty()) + word.chars().count();
        if need > w && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(word);
        while cur.chars().count() > w {
            let head: String = cur.chars().take(w).collect();
            cur = cur.chars().skip(w).collect();
            out.push(head);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const README: &str = "   I) Language codes.\n\n   M     Mandarin\n   -TY   Teletype or other digital Station (RTTY/SITOR/..)\n\n   II) Country codes.\n\n   TWN  Taiwan\n   D    Germany\n\n   III) Target-area codes.\n   EAs - East Asia\n\n   IV) Transmitter site codes.\n\n   TWN: h-Huwei 23N43-120E18\n   D: p-Pinneberg 53N40-09E48\n";
    const SKED: &str = "BC B26 - x\n         Valid October 25, 2026 - March 28, 2027\n\
5010          0200-0230       TWN Radio Taiwan Int.        M   EAs         h\n\
5010          1100-1200 irr   TWN Radio Taiwan Int.        M   EAs         h\n\
147.3         0000-2400       D   DWD Pinneberg RTTY       -TY Eu          p\n\
3855          0000-2400       D   DWD Fax Pinneberg            Eu          p\n";

    fn get(d: &[Detail], k: &str) -> String {
        d.iter()
            .find(|x| x.0 == k)
            .map(|x| x.1.clone())
            .unwrap_or_default()
    }

    #[test]
    fn a_broadcast_spelled_out() {
        let s = Schedule::parse(SKED);
        let r = Readme::parse(README);
        let e = s.entries.iter().find(|e| e.khz == 5010.0).unwrap();
        let now = UtcNow {
            hhmm: 100,
            weekday: 5,
        };
        let d = details(&s, e, Some(&r), Some((54.84, 23.83)), now, 120);
        assert_eq!(get(&d, "Name"), "Radio Taiwan Int.");
        assert_eq!(get(&d, "Frequency"), "5010 kHz (60 m)");
        assert_eq!(get(&d, "Type"), "Broadcast");
        assert_eq!(get(&d, "Country"), "Taiwan (TWN)");
        assert_eq!(
            get(&d, "On air"),
            "No; next at 0200 UTC (0400 local), in 1 h"
        );
        assert_eq!(get(&d, "Time slots UTC"), "0200-0230, 1100-1200 irr");
        assert_eq!(
            get(&d, "Time slots Local"),
            "0400-0430, 1300-1400 irr (UTC+2)"
        );
        assert_eq!(get(&d, "Language"), "Mandarin (M)");
        assert_eq!(get(&d, "Target"), "East Asia (EAs)");
        assert_eq!(get(&d, "Location"), "Huwei, Taiwan, 23°43'N 120°18'E");
        assert!(get(&d, "Distance").contains("km, bearing"), "{d:?}");
        assert_eq!(get(&d, "Notes"), "irr: Irregular operation");
        assert!(get(&d, "Schedule").starts_with("EiBi B26, valid October"));
        assert!(d.iter().any(|x| x.0 == "Slots"));
    }

    #[test]
    fn language_names_without_their_notes() {
        assert_eq!(short_language("Amoy: S China (25m), Taiwan (15m)"), "Amoy");
        assert_eq!(short_language("Arabic (300m)"), "Arabic");
        assert_eq!(short_language("Mandarin"), "Mandarin");
    }

    #[test]
    fn types_from_the_readme_and_the_name() {
        let s = Schedule::parse(SKED);
        let r = Readme::parse(README);
        let ty =
            |k: f64| station_type(&s, s.entries.iter().find(|e| e.khz == k).unwrap(), Some(&r));
        assert_eq!(
            ty(147.3),
            "Teletype or other digital Station (RTTY/SITOR/..)"
        );
        assert_eq!(ty(3855.0), "Weather fax");
    }

    #[test]
    fn special_days_and_coordinates_and_bearings() {
        assert_eq!(days_note("1.Sa"), "First Saturday of the month");
        assert_eq!(days_note("Last7"), "Last Sunday of the month");
        assert_eq!(days_note("altFr"), "Alternating Fridays");
        assert_eq!(days_note("15Sep"), "Only on 15 Sep");
        assert_eq!(days_note("MF-15"), "Days: MF-15");
        assert_eq!(coord_label(-26.5833, 28.1333), "26°35'S 28°08'E");
        assert_eq!(utc_label(-210), "UTC-3:30");
        assert_eq!(local_hhmm(2330, 120), "0130");
        // Vilnius to the east is east
        assert_eq!(compass(bearing_deg((54.7, 25.3), (54.7, 40.0))), "E");
        assert_eq!(compass(bearing_deg((54.7, 25.3), (10.0, 25.3))), "S");
    }

    #[test]
    fn lines_line_up_and_wrap() {
        let d = vec![
            ("Name".to_string(), "Radio".to_string()),
            ("On air".to_string(), "one two three four".to_string()),
            (String::new(), "more".to_string()),
        ];
        let l = lines(&d, 20);
        assert_eq!(l[0].0, "Name:   Radio");
        assert_eq!(l[1].0, "On air: one two");
        assert_eq!(l[2].0, "        three four");
        assert_eq!(l[3].0, "        more");
    }
}
