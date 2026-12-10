//! RTTY in the Regulars view (SPECIFICATION.md 61): an entry line as a
//! sighting of the station that sent it, found as the view finds it
//! ([`Stations::identify`]: the call after `DE`, the frequency, the
//! bulletin's origin) in the built-in table; else by the call after `DE`
//! alone. An entry tied to no station, or too short to be more than noise,
//! is left out. The lines carry no local offset: the hours are UTC.

use std::sync::OnceLock;

use super::messages::from_line;
use super::stations::{self, Stations};
use crate::regulars::Sighting;

/// Fewer characters than this in an entry are noise between transmissions.
const MIN_CHARS: usize = 20;

fn table() -> &'static Stations {
    static T: OnceLock<Stations> = OnceLock::new();
    T.get_or_init(Stations::builtin)
}

pub fn sightings(line: &str) -> Vec<Sighting> {
    let Some(e) = from_line(line) else {
        return Vec::new();
    };
    if e.text.chars().filter(|c| !c.is_whitespace()).count() < MIN_CHARS {
        return Vec::new();
    }
    let v = table().identify(&stations::Query {
        khz: e.src.khz,
        utc: e.start as f64,
        text: &e.text,
        loc: None,
        earlier: None,
    });
    let mut tags = Vec::new();
    let (key, pos) = match v.station {
        Some(s) => {
            tags.push(format!("name:{}", s.name));
            tags.push(format!("country:{}", s.country));
            tags.push(format!("how:{}", v.how.label()));
            (s.call.clone(), Some((s.lat, s.lon)))
        }
        None => match stations::de_call(&e.text) {
            Some(c) => (c, None),
            None => return Vec::new(),
        },
    };
    if let Some(o) = stations::wmo_origin(&e.text) {
        tags.push(format!("origin:{o}"));
    }
    if let Some(h) = e.text.lines().take(4).find_map(|l| {
        let w = l.split_whitespace().next()?;
        (w.len() == 6
            && w[..4].chars().all(|c| c.is_ascii_uppercase())
            && w[4..].chars().all(|c| c.is_ascii_digit()))
        .then(|| w.to_string())
    }) {
        tags.push(format!("bulletin:{h}"));
    }
    if !e.src.pair.is_empty() {
        tags.push(format!("pair:{}", e.src.pair));
    }
    vec![Sighting {
        key,
        utc: e.start,
        offset: 0,
        khz: Some(e.src.khz),
        pos,
        tags,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_is_its_stations_by_the_call_or_the_frequency() {
        let st = table().all()[0].clone();
        let line = |khz: f64, text: &str| {
            format!(
                r#"{{"v":1,"mode":"rtty","utc":"2026-12-08T06:00:12Z","end":"2026-12-08T06:12:40Z","khz":{khz},"kind":"msg","id":"1","complete":true,"chars":40,"pair":"50/450","vfo":"Master","text":{}}}"#,
                serde_json::Value::from(text)
            )
        };
        let by_call = sightings(&line(
            1234.0,
            &format!("CQ CQ DE {} {} RYRYRYRYRYRYRYRY", st.call, st.call),
        ));
        assert_eq!(by_call.len(), 1);
        assert_eq!(by_call[0].key, st.call);
        assert_eq!(by_call[0].pos, Some((st.lat, st.lon)));
        assert!(by_call[0].tags.contains(&format!("name:{}", st.name)));
        let bulletin = sightings(&line(
            st.khz,
            "FQEW77 EDZW 300600\nSEA STATE MODERATE NORTH SEA",
        ));
        assert_eq!(bulletin[0].key, st.call, "{bulletin:?}");
        assert!(bulletin[0].tags.contains(&"origin:EDZW".to_string()));
        assert!(bulletin[0].tags.contains(&"bulletin:FQEW77".to_string()));
        // an unknown station by its call; noise; nobody
        let other = sightings(&line(9999.0, "CQ CQ DE XX9ABC XX9ABC RYRYRYRYRYRY"));
        assert_eq!((other[0].key.as_str(), other[0].pos), ("XX9ABC", None));
        assert!(sightings(&line(st.khz, "RY RY")).is_empty());
        assert!(sightings(&line(9999.0, "THE QUICK BROWN FOX JUMPS OVER")).is_empty());
    }
}
