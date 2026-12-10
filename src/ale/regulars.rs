//! ALE in the Regulars view (SPECIFICATION.md 60.5, 61): a day-file line as
//! the sighting of the station that sent it (its address, `from`), so an
//! address heard on 3 of the last 7 days is a regular whether a list knows
//! it or not. A call with no caller (a frame caught without its end) is
//! left out. The hours are UTC, as the networks' schedules.

use super::record::Record;
use crate::regulars::Sighting;

/// The sighting of a line: the caller, the channel, its position when a
/// list gave one, and the tags the detail shows (`kind:`, `net:`, `who:`,
/// `place:`, `to:`).
pub fn sightings(line: &str) -> Vec<Sighting> {
    let Some(r) = Record::from_line(line) else {
        return Vec::new();
    };
    if r.from.is_empty() {
        return Vec::new();
    }
    let mut tags = vec![format!("kind:{}", r.kind.name())];
    if let Some(st) = &r.from_st {
        for (k, v) in [("net", &st.net), ("who", &st.who), ("place", &st.place)] {
            if !v.trim().is_empty() {
                tags.push(format!("{k}:{}", v.trim()));
            }
        }
    }
    tags.extend(r.to.iter().map(|t| format!("to:{t}")));
    vec![Sighting {
        key: r.from.clone(),
        utc: r.utc,
        offset: 0,
        khz: (r.khz > 0.0).then_some(r.khz),
        pos: r.from_st.as_ref().filter(|s| !s.approx).and_then(|s| s.pos),
        tags,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ale::record::tests::rec;

    #[test]
    fn a_call_is_its_callers_sighting() {
        let r = rec();
        let s = sightings(&r.to_line());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].key, "XYZ1");
        assert_eq!(s[0].khz, Some(11226.0));
        assert_eq!(s[0].pos, Some((38.76, -27.09)));
        for t in [
            "kind:AMD",
            "net:HFGCS",
            "who:HFGCS Lajes",
            "to:ABC",
            "to:@?@",
        ] {
            assert!(s[0].tags.contains(&t.to_string()), "{t}: {:?}", s[0].tags);
        }
    }

    #[test]
    fn an_approximate_place_is_no_position_and_no_caller_no_sighting() {
        let mut r = rec();
        r.from_st.as_mut().unwrap().approx = true;
        assert_eq!(sightings(&r.to_line())[0].pos, None);
        r.from.clear();
        assert!(sightings(&r.to_line()).is_empty());
        assert!(sightings(r#"{"v":1,"mode":"rtty"}"#).is_empty());
    }
}
