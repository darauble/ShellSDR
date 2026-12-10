//! NAVTEX in the Regulars view (SPECIFICATION.md 61): a message line as a
//! sighting of the station that sent it, keyed by its transmitter letter
//! (B1) and the frequency (`K/518`), as NAVTEX itself tells stations apart.
//! Free text (no `ZCZC` header) is left out. The lines carry no local
//! offset: the hours are UTC, as the stations' schedules.

use super::frame::Kind;
use super::record::Record;
use crate::regulars::Sighting;

/// The key of a station: `K/518`, `B/4209.5`.
pub fn key(b1: char, khz: f64) -> String {
    let k = (khz * 10.0).round() / 10.0;
    if k.fract() == 0.0 {
        format!("{b1}/{k:.0}")
    } else {
        format!("{b1}/{k:.1}")
    }
}

pub fn sightings(line: &str) -> Vec<Sighting> {
    let Some(r) = Record::from_line(line) else {
        return Vec::new();
    };
    let (Kind::Message, Some(b1)) = (r.kind, r.b1) else {
        return Vec::new();
    };
    let mut tags = Vec::new();
    if let Some(s) = &r.st {
        tags.push(format!("name:{}", s.name));
        if !s.country.is_empty() {
            tags.push(format!("country:{}", s.country));
        }
    }
    if let Some(b2) = r.b2 {
        tags.push(format!("subj:{b2} {}", super::record::subject(Some(b2))));
    }
    tags.push(format!(
        "got:{}",
        if r.complete { "complete" } else { "incomplete" }
    ));
    vec![Sighting {
        key: key(b1, r.khz),
        utc: r.utc,
        offset: 0,
        khz: Some(r.khz),
        pos: r.st.as_ref().map(|s| (s.lat, s.lon)),
        tags,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_is_its_transmitters_and_free_text_nobodys() {
        let line = r#"{"v":1,"utc":"2026-12-08T06:20:00Z","end":"2026-12-08T06:22:00Z","khz":518.0,"kind":"msg","id":"KA12","b1":"K","b2":"A","nr":12,"complete":true,"lost":0,"chars":300,"st":{"name":"Niton","country":"United Kingdom","lat":50.58,"lon":-1.3,"how":"letter"},"src":"NAVTEX 518.0 kHz","text":"ZCZC KA12\nNNNN"}"#;
        let v = sightings(line);
        assert_eq!(v.len(), 1, "{line}");
        let s = &v[0];
        assert_eq!(s.key, "K/518");
        assert_eq!(
            (s.offset, s.khz, s.pos),
            (0, Some(518.0), Some((50.58, -1.3)))
        );
        for t in [
            "name:Niton",
            "country:United Kingdom",
            "subj:A Navigational warning",
            "got:complete",
        ] {
            assert!(s.tags.contains(&t.to_string()), "{t}: {:?}", s.tags);
        }
        assert_eq!(key('B', 4209.5), "B/4209.5");
        let text = r#"{"v":1,"utc":"2026-12-08T06:20:00Z","end":"2026-12-08T06:22:00Z","khz":518.0,"kind":"text","lost":0,"chars":30,"src":"NAVTEX 518.0 kHz","text":"RYRY"}"#;
        assert!(sightings(text).is_empty());
        // an RTTY line in a shared folder
        assert!(
            sightings(
                r#"{"v":1,"mode":"rtty","utc":"2026-12-08T06:20:00Z","kind":"msg","text":""}"#
            )
            .is_empty()
        );
    }
}
