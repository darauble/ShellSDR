//! The EiBi shortwave schedule (spec 54): Eike Bierwirth's frequency list
//! (`freq-Xzz.txt` or `sked-Xzz.csv`) and its `README.TXT` with the codes
//! and the transmitter sites, grouped into one entry per station on a
//! frequency, looked up by frequency, found by text.

pub mod details;
pub mod module;
pub mod parse;
pub mod readme;
pub mod schedule;
pub mod tuning;
pub mod update;

use std::collections::HashMap;

pub use readme::Readme;
pub use schedule::{Entry, OnAir, Schedule, Slot};

/// An interned string's index.
pub type Sym = u32;

/// Strings stored once (station names, languages, targets and sites repeat
/// thousands of times).
#[derive(Debug, Clone, Default)]
pub struct Strings {
    list: Vec<Box<str>>,
    index: HashMap<Box<str>, Sym>,
}

impl Strings {
    pub fn intern(&mut self, s: &str) -> Sym {
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let i = self.list.len() as Sym;
        self.list.push(s.into());
        self.index.insert(s.into(), i);
        i
    }

    pub fn get(&self, s: Sym) -> &str {
        self.list.get(s as usize).map_or("", |b| b)
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

/// When a slot airs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Days {
    /// Every day (the column empty, or a mode such as `USB`).
    Daily,
    /// Weekdays, bit 0 = Sunday ... bit 6 = Saturday (as a bookmark's days).
    Mask(u8),
    /// Anything else, kept as written (`irr`, `alt`, `22Nov`, `1.Su`,
    /// `Last7`...): it may be on air.
    Other(Sym),
}

/// The two-letter weekday names, Sunday first.
pub const DAY_NAMES: [&str; 7] = ["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"];

/// Read an EiBi Days column. Weekday names (`Mo`, `Mo-Fr`, `We-Mo`,
/// `Tu,Fr`, `SaSu`) and digit sets (`1245`, 1 = Monday) give a mask; an
/// empty column or a mode (`USB`, `LSB`) every day; anything else is kept.
pub fn parse_days(s: &str, strings: &mut Strings) -> Days {
    let s = s.trim();
    if s.is_empty() || s == "USB" || s == "LSB" {
        return Days::Daily;
    }
    if s.bytes().all(|b| (b'1'..=b'7').contains(&b)) {
        let mut m = 0u8;
        for b in s.bytes() {
            m |= 1 << ((b - b'0') % 7);
        }
        return Days::Mask(m);
    }
    weekday_mask(s).map_or_else(|| Days::Other(strings.intern(s)), Days::Mask)
}

fn day_index(name: &str) -> Option<u8> {
    DAY_NAMES.iter().position(|d| *d == name).map(|i| i as u8)
}

/// `Mo-Fr`, `Tu,Fr`, `SaSu`, `We-Mo` (wrapping) as a mask.
fn weekday_mask(s: &str) -> Option<u8> {
    let b = s.as_bytes();
    let mut m = 0u8;
    let mut i = 0;
    let mut prev: Option<u8> = None;
    let mut range = false;
    while i < b.len() {
        match b[i] {
            b',' => {
                prev = None;
                i += 1;
            }
            b'-' => {
                prev?;
                range = true;
                i += 1;
            }
            _ => {
                let d = day_index(s.get(i..i + 2)?)?;
                if range {
                    let mut k = prev?;
                    while k != d {
                        k = (k + 1) % 7;
                        m |= 1 << k;
                    }
                    range = false;
                }
                m |= 1 << d;
                prev = Some(d);
                i += 2;
            }
        }
    }
    (!range && m != 0).then_some(m)
}

/// A mask as EiBi writes it: runs of three or more as `Mo-Fr`, the rest
/// listed (`Tu,Fr`); every day as an empty string.
pub fn days_label(mask: u8) -> String {
    if mask & 0x7f == 0x7f {
        return String::new();
    }
    // Monday first, as the schedule does.
    let order = [1u8, 2, 3, 4, 5, 6, 0];
    let on = |k: usize| mask & (1 << order[k]) != 0;
    let mut parts = Vec::new();
    let mut k = 0;
    while k < 7 {
        if !on(k) {
            k += 1;
            continue;
        }
        let start = k;
        while k + 1 < 7 && on(k + 1) {
            k += 1;
        }
        let name = |j: usize| DAY_NAMES[order[j] as usize];
        match k - start {
            0 => parts.push(name(start).to_string()),
            1 => parts.push(format!("{},{}", name(start), name(k))),
            _ => parts.push(format!("{}-{}", name(start), name(k))),
        }
        k += 1;
    }
    parts.join(",")
}

/// Latin-1 bytes as text (both EiBi files are ISO-8859-1); a file that is
/// valid UTF-8 is taken as it is.
pub fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mask(s: &str) -> Days {
        parse_days(s, &mut Strings::default())
    }

    const SU: u8 = 1;
    const MO: u8 = 2;
    const TU: u8 = 4;
    const WE: u8 = 8;
    const TH: u8 = 16;
    const FR: u8 = 32;
    const SA: u8 = 64;

    #[test]
    fn every_days_form_of_b26() {
        assert_eq!(mask(""), Days::Daily);
        assert_eq!(mask("USB"), Days::Daily);
        assert_eq!(mask("Mo"), Days::Mask(MO));
        assert_eq!(mask("Mo-Fr"), Days::Mask(MO | TU | WE | TH | FR));
        assert_eq!(mask("We-Mo"), Days::Mask(WE | TH | FR | SA | SU | MO));
        assert_eq!(mask("Tu,Fr"), Days::Mask(TU | FR));
        assert_eq!(mask("SaSu"), Days::Mask(SA | SU));
        assert_eq!(mask("Th,Sa"), Days::Mask(TH | SA));
        assert_eq!(mask("1245"), Days::Mask(MO | TU | TH | FR));
        assert_eq!(mask("157"), Days::Mask(MO | FR | SU));
        for other in ["irr", "alt", "22Nov", "1.Su", "Last7", "spur", "Mo-"] {
            assert!(matches!(mask(other), Days::Other(_)), "{other}");
        }
    }

    #[test]
    fn masks_are_written_back_as_eibi_does() {
        assert_eq!(days_label(MO | TU | WE | TH | FR), "Mo-Fr");
        assert_eq!(days_label(TU | FR), "Tu,Fr");
        assert_eq!(days_label(SA | SU), "Sa,Su");
        assert_eq!(days_label(0x7f), "");
        assert_eq!(days_label(MO | WE | TH | FR), "Mo,We-Fr");
    }

    #[test]
    fn latin1_is_decoded() {
        assert_eq!(decode(b"R\xe1di\xf3"), "Rádió");
        assert_eq!(decode("Rádió".as_bytes()), "Rádió");
    }
}
