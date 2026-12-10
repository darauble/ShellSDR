//! Amateur call signs (spec 60.5): whether an ALE address is one, and its
//! country from the ITU series (`data/prefixes.csv`), for an approximate
//! distance (the capital's position).

use std::sync::OnceLock;

/// A country by its call sign series.
#[derive(Debug, Clone, PartialEq)]
pub struct Country {
    pub name: String,
    pub lat: f64,
    pub lon: f64,
}

struct Series {
    from: String,
    to: String,
    country: Country,
}

fn table() -> &'static [Series] {
    static T: OnceLock<Vec<Series>> = OnceLock::new();
    T.get_or_init(|| {
        include_str!("data/prefixes.csv")
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("from,"))
            .filter_map(|l| {
                let f: Vec<&str> = l.split(',').collect();
                Some(Series {
                    from: f.first()?.to_string(),
                    to: f.get(1)?.to_string(),
                    country: Country {
                        name: f.get(2)?.to_string(),
                        lat: f.get(3)?.parse().ok()?,
                        lon: f.get(4)?.parse().ok()?,
                    },
                })
            })
            .collect()
    })
}

/// Whether `address` reads as an amateur call sign as HFLink's standard
/// makes them: a prefix of one to three characters with a letter in it, a
/// digit, one to four letters, then optionally a digit and up to three more
/// characters (`KQ6XA`, `SL3ZXB`, `VR2KQ6XA`, `KQ6XA1MM`).
pub fn is_call_sign(address: &str) -> bool {
    let b = address.as_bytes();
    if !(3..=15).contains(&b.len())
        || !b
            .iter()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return false;
    }
    // The call's own digit: the last digit before a run of letters, after a
    // prefix with a letter in it (a prefix may end in a digit: 9A1AA).
    (1..b.len().min(4)).any(|d| {
        let prefix = &b[..d];
        let rest = &b[d..];
        let letters = rest[1..]
            .iter()
            .take_while(|c| c.is_ascii_uppercase())
            .count();
        rest[0].is_ascii_digit()
            && prefix.iter().any(u8::is_ascii_uppercase)
            && (1..=4).contains(&letters)
            && {
                let tail = &rest[1 + letters..];
                tail.is_empty() || (tail[0].is_ascii_digit() && tail.len() <= 4)
            }
    })
}

/// The country of a call sign's series: the longest series that matches.
pub fn country(call: &str) -> Option<&'static Country> {
    let call = call.to_ascii_uppercase();
    // A prefix before the call sign (`VR2KQ6XA`, from `VR2/KQ6XA`) is the
    // country it is used in: the series is read from the start either way.
    table()
        .iter()
        .filter(|s| {
            let n = s.from.len();
            call.len() >= n && {
                let head = &call[..n];
                head >= s.from.as_str() && head <= s.to.as_str()
            }
        })
        .max_by_key(|s| s.from.len())
        .map(|s| &s.country)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_signs_are_told_from_other_addresses() {
        for c in [
            "KQ6XA", "SL3ZXB", "VR2KQ6XA", "KQ6XA1MM", "9A1AA", "LY2BIS", "G4ABC", "2E0XYZ",
        ] {
            assert!(is_call_sign(c), "{c}");
        }
        for a in [
            "PLA", "KAD3", "A44", "HFL", "@?@", "1009", "USMANQ7X", "ABCDEFG",
        ] {
            assert!(!is_call_sign(a), "{a}");
        }
    }

    #[test]
    fn the_longest_series_wins() {
        let c = |s| country(s).map(|c| c.name.as_str());
        assert_eq!(c("SL3ZXB"), Some("Sweden"));
        assert_eq!(c("LY2BIS"), Some("Lithuania"));
        assert_eq!(c("KQ6XA"), Some("United States"));
        assert_eq!(c("AA1A"), Some("United States"));
        assert_eq!(c("BV2AA"), Some("Taiwan"));
        assert_eq!(c("BA1AA"), Some("China"));
        assert_eq!(c("9A1AA"), Some("Croatia"));
        assert_eq!(c("2E0XYZ"), Some("United Kingdom"));
        assert_eq!(c("VR2KQ6XA"), Some("Hong Kong"));
        assert_eq!(c("OH2ABC"), Some("Finland"));
        assert_eq!(c("QQ1AA"), None);
    }

    #[test]
    fn the_table_reads_whole() {
        assert!(table().len() > 250);
        assert!(
            table()
                .iter()
                .all(|s| s.from.len() == s.to.len() && s.from <= s.to)
        );
        assert!(
            table()
                .iter()
                .all(|s| s.country.lat.abs() <= 90.0 && s.country.lon.abs() <= 180.0)
        );
    }
}
