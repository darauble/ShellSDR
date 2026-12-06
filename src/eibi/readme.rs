//! EiBi's `README.TXT`, part D: the language (I), country (II),
//! target-area (III) and transmitter-site (IV) codes; the sites with their
//! coordinates.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// A transmitter site.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    /// `k`, or empty for the country's main (or only) site.
    pub code: String,
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

/// The README's code tables.
#[derive(Debug, Clone, Default)]
pub struct Readme {
    pub languages: HashMap<String, String>,
    pub countries: HashMap<String, String>,
    pub targets: HashMap<String, String>,
    /// By country (ITU code).
    pub sites: HashMap<String, Vec<Site>>,
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    None,
    Languages,
    Countries,
    Targets,
    Sites,
}

/// The README next to `schedule`, in any letter case (`README.TXT`,
/// `readme.txt`, `ReadMe.txt`).
pub fn find_next_to(schedule: &Path) -> Option<PathBuf> {
    let dir = schedule.parent()?;
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("readme.txt"))
        })
}

impl Readme {
    pub fn parse(text: &str) -> Self {
        let mut r = Readme::default();
        let mut part = Part::None;
        let mut country = String::new();
        for line in text.lines() {
            let line = line.trim_end_matches('\r');
            let t = line.trim();
            // `I) Language codes.` (the overview above lists them with more
            // blanks: `I)   Language codes.`)
            if let Some(p) = part_title(t) {
                part = p;
                continue;
            }
            match part {
                Part::None => {}
                Part::Languages | Part::Countries | Part::Targets => {
                    let Some((code, text)) = code_line(line) else {
                        continue;
                    };
                    // languages and countries: `A`, `-CW`, `LTU`; targets
                    // `Af  - Africa` (prose lines are neither)
                    let fits = if part == Part::Targets {
                        text.starts_with("- ")
                    } else {
                        code.bytes()
                            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'-')
                    };
                    if !fits {
                        continue;
                    }
                    let map = match part {
                        Part::Languages => &mut r.languages,
                        Part::Countries => &mut r.countries,
                        _ => &mut r.targets,
                    };
                    let text = if part == Part::Languages {
                        strip_iso(text)
                    } else {
                        // `Taiwan *`: `*` marks a non-official code
                        text.trim_start_matches("- ").trim_end_matches('*').trim()
                    };
                    map.entry(code.to_string())
                        .or_insert_with(|| text.to_string());
                }
                Part::Sites => {
                    let item = if let Some(rest) = line.strip_prefix("   ")
                        && let Some((c, item)) = rest.split_once(':')
                        && (1..=3).contains(&c.len())
                        && c.bytes().all(|b| b.is_ascii_uppercase())
                    {
                        country = c.to_string();
                        item
                    } else if line.starts_with("     ") && !country.is_empty() {
                        line
                    } else {
                        if !line.starts_with(' ') && !t.is_empty() {
                            country.clear();
                        }
                        continue;
                    };
                    if let Some(s) = site_item(item) {
                        r.sites.entry(country.clone()).or_default().push(s);
                    }
                }
            }
        }
        r
    }

    /// The site of a schedule line's `site` column for a station of
    /// country `itu`: `k` (a site of `itu`), `/BEN-p` (site `p` in Benin),
    /// `/KWT` or empty (the country's main or only site).
    pub fn site(&self, itu: &str, column: &str) -> Option<&Site> {
        let column = column.trim().trim_start_matches('-');
        let (country, code) = match column.strip_prefix('/') {
            Some(rest) => rest.split_once('-').unwrap_or((rest, "")),
            None => (itu, column),
        };
        let sites = self.sites.get(country)?;
        if code.is_empty() {
            return sites
                .iter()
                .find(|s| s.code.is_empty())
                .or_else(|| (sites.len() == 1).then(|| &sites[0]));
        }
        sites.iter().find(|s| s.code == code)
    }
}

fn part_title(t: &str) -> Option<Part> {
    let p = match t {
        "I) Language codes." => Part::Languages,
        "II) Country codes." => Part::Countries,
        "III) Target-area codes." => Part::Targets,
        "IV) Transmitter site codes." => Part::Sites,
        _ => return None,
    };
    Some(p)
}

/// `   ABW  Aruba`: a code three blanks in, then its text.
fn code_line(line: &str) -> Option<(&str, &str)> {
    let rest = line.strip_prefix("   ")?;
    if rest.starts_with(' ') {
        return None;
    }
    let (code, text) = rest.split_once(' ')?;
    let text = text.trim();
    (!code.is_empty() && code.len() <= 4 && !text.is_empty()).then_some((code, text))
}

/// `Arabic (300m)    [arb]` without the ISO code.
fn strip_iso(text: &str) -> &str {
    match text.rfind('[') {
        Some(i) if text.ends_with(']') => text[..i].trim(),
        _ => text,
    }
}

/// `k-Kabul / Pol-e-Charkhi 34N32-69E20`, `Meyerton 26S35-28E08 except:`.
fn site_item(item: &str) -> Option<Site> {
    let item = item.trim().trim_end_matches("except:").trim();
    let (code, rest) = match item.split_once('-') {
        Some((c, rest)) if is_site_code(c) => (c, rest),
        _ => ("", item),
    };
    let (at, lat, lon) = find_coord(rest)?;
    let name = rest[..at].trim().trim_end_matches(',').trim();
    Some(Site {
        code: code.to_string(),
        name: name.to_string(),
        lat,
        lon,
    })
}

/// A site code: one letter (`L`), or up to three lower-case letters or
/// digits (`ct`, `xx`).
fn is_site_code(c: &str) -> bool {
    (c.len() == 1 && c.bytes().all(|b| b.is_ascii_alphanumeric()))
        || ((1..=3).contains(&c.len())
            && c.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

/// The first `34N32-69E20` or `26S07'40"-28E12'20"` in `s`: where it starts
/// and the degrees.
pub fn find_coord(s: &str) -> Option<(usize, f64, f64)> {
    let b = s.as_bytes();
    (0..b.len())
        .filter(|&i| b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_digit()))
        .find_map(|i| coord_at(&s[i..]).map(|(lat, lon)| (i, lat, lon)))
}

fn coord_at(s: &str) -> Option<(f64, f64)> {
    let mut p = Cursor {
        s: s.as_bytes(),
        i: 0,
    };
    let lat = p.angle(b'N', b'S')?;
    p.eat(b'-')?;
    let lon = p.angle(b'E', b'W')?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&lon)).then_some((lat, lon))
}

struct Cursor<'a> {
    s: &'a [u8],
    i: usize,
}

impl Cursor<'_> {
    fn eat(&mut self, c: u8) -> Option<()> {
        (self.s.get(self.i) == Some(&c)).then(|| self.i += 1)
    }

    fn digits(&mut self, max: usize) -> Option<f64> {
        let start = self.i;
        while self.i < self.s.len() && self.i - start < max && self.s[self.i].is_ascii_digit() {
            self.i += 1;
        }
        if self.i == start {
            return None;
        }
        std::str::from_utf8(&self.s[start..self.i])
            .ok()?
            .parse()
            .ok()
    }

    /// `34N32`, `26S07'40"`: degrees, the hemisphere, minutes, maybe
    /// seconds.
    fn angle(&mut self, pos: u8, neg: u8) -> Option<f64> {
        let deg = self.digits(3)?;
        let sign = match self.s.get(self.i)? {
            c if *c == pos => 1.0,
            c if *c == neg => -1.0,
            _ => return None,
        };
        self.i += 1;
        let min = self.digits(2)?;
        let mut sec = 0.0;
        if self.eat(b'\'').is_some() {
            sec = self.digits(2)?;
            self.eat(b'"');
        }
        Some(sign * (deg + min / 60.0 + sec / 3600.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const SAMPLE: &str = "D) Codes used.
   I)   Language codes.
   II)  Country codes.

   I) Language codes.

   -CW   Morse Station
   A     Arabic (300m)                                                       [arb]
         Zomi-Chin: see Chin-Zomi (C-Z)

   II) Country codes.
   Countries are referred to by their ITU code

   AFS  South Africa
   LTU  Lithuania
   TWN  Taiwan *

   III) Target-area codes.
   Af  - Africa
   ME  - Middle East

   IV) Transmitter site codes.
   One-letter or two-letter codes for different transmitter sites within one country.

   AFG: k-Kabul / Pol-e-Charkhi 34N32-69E20
        x-Khost 33N14-69E49
   AFS: Meyerton 26S35-28E08 except:
        ct-Cape Town 33S41-18E42
        j-Johannesburg 26S07'40\"-28E12'20\"
   AGL: L-Luena (Moxico) 11S47'00\"-19E55'19\"
   ARG: xx-Unknown site
   ASC: Ascension Island, 07S54-14W23
   LTU: Sitkunai 55N02'37\"-23E48'28\" except:
        v-Viesintos 55N42-24E59

US Air Force Messages: Sites are ALS-e, ASC
";

    #[test]
    fn the_four_tables() {
        let r = Readme::parse(SAMPLE);
        assert_eq!(r.languages["A"], "Arabic (300m)");
        assert_eq!(r.languages["-CW"], "Morse Station");
        assert!(!r.languages.contains_key("Zomi-Chin:"));
        assert_eq!(r.countries["LTU"], "Lithuania");
        assert_eq!(r.countries["TWN"], "Taiwan");
        assert!(!r.countries.contains_key("Countries"));
        assert_eq!(r.targets["ME"], "Middle East");
        let k = r.site("AFG", "k").unwrap();
        assert_eq!(k.name, "Kabul / Pol-e-Charkhi");
        assert!((k.lat - (34.0 + 32.0 / 60.0)).abs() < 1e-9);
        assert_eq!(r.site("AFG", "x").unwrap().name, "Khost");
        // the main site, before `except:`
        let m = r.site("AFS", "").unwrap();
        assert_eq!(m.name, "Meyerton");
        assert!(m.lat < 0.0);
        let j = r.site("AFS", "j").unwrap();
        assert!((j.lon - (28.0 + 12.0 / 60.0 + 20.0 / 3600.0)).abs() < 1e-9);
        assert_eq!(r.site("AGL", "L").unwrap().name, "Luena (Moxico)");
        assert!(r.site("ARG", "xx").is_none(), "no coordinates");
        // a site abroad, and the only site of a country
        assert_eq!(r.site("USA", "/ASC").unwrap().name, "Ascension Island");
        assert_eq!(r.site("G", "/AFS-ct").unwrap().name, "Cape Town");
        assert_eq!(r.site("LTU", "").unwrap().name, "Sitkunai");
        assert!(r.site("ASC", "").unwrap().lon < 0.0);
        assert!(!r.sites.contains_key("US Air Force Messages"));
    }

    #[test]
    fn coordinates_with_and_without_seconds() {
        let (at, lat, lon) = find_coord("Sitkunai 55N02'37\"-23E48'28\"").unwrap();
        assert_eq!(at, 9);
        assert!((lat - 55.043_611).abs() < 1e-5);
        assert!((lon - 23.807_777).abs() < 1e-5);
        let (_, lat, lon) = find_coord("Riyadh 24N30-46E23").unwrap();
        assert_eq!((lat, lon), (24.5, 46.0 + 23.0 / 60.0));
        assert!(find_coord("Unknown site").is_none());
    }
}
