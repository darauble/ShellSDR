//! WSJT in the Regulars view (SPECIFICATION.md 61, 71.6): a day-file line
//! as the sighting of the call that sent it, so a call heard on 5 of the
//! last 7 days is a regular. A hash not yet resolved (`<...>`), a line without a
//! caller and a balloon's telemetry (its callsign is data) are left out.
//! The hours are UTC: propagation keeps to UTC.

use super::record::Record;
use crate::regulars::Sighting;

/// The sighting of a line: the caller, its dial (kHz), its locator's
/// position, and the tags the detail shows (`mode:`, `grid:`, `to:`).
pub fn sightings(line: &str) -> Vec<Sighting> {
    let Some(r) = Record::from_line(line) else {
        return Vec::new();
    };
    if r.call.is_empty() || r.call.contains('<') || r.tele.is_some() {
        return Vec::new();
    }
    let mut tags = vec![format!("mode:{}", r.sub.name())];
    if !r.grid.is_empty() {
        tags.push(format!("grid:{}", r.grid));
    }
    if !r.to.is_empty() && !r.to.contains('<') {
        tags.push(format!("to:{}", r.to));
    }
    if r.cq {
        tags.push("cq".into());
    }
    vec![Sighting {
        key: r.call.clone(),
        utc: r.utc,
        offset: 0,
        khz: (r.dial_hz > 0.0).then_some((r.dial_hz / 100.0).round() / 10.0),
        pos: super::grid::to_lat_lon(&r.grid),
        tags,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wsjt::dials::{Dial, Sub};
    use crate::wsjt::worker::Decode;

    fn line(text: &str, sub: Sub, hz: f64) -> String {
        let d = Decode {
            text: text.into(),
            af_hz: 1200.0,
            snr_db: -12.0,
            dt_s: 0.1,
            drift_hz: None,
            wspr: None,
        };
        Record::from_decode(&d, Dial::new(hz, sub), 1_800_000_015, "Master", None).to_line()
    }

    #[test]
    fn a_decode_is_its_callers_sighting() {
        let s = sightings(&line("CQ DL1ABC JO62", Sub::Ft8, 14_074_000.0));
        assert_eq!(s.len(), 1);
        assert_eq!(
            (s[0].key.as_str(), s[0].khz, s[0].offset),
            ("DL1ABC", Some(14074.0), 0)
        );
        assert!(s[0].pos.is_some());
        assert_eq!(s[0].tags, ["mode:FT8", "grid:JO62", "cq"]);
        let s = sightings(&line("LY2BOS DL1ABC -05", Sub::Ft4, 14_080_000.0));
        assert_eq!(s[0].key, "DL1ABC");
        assert_eq!(s[0].tags, ["mode:FT4", "to:LY2BOS"]);
        assert_eq!(s[0].pos, None);
    }

    #[test]
    fn hashed_calls_telemetry_and_other_lines_are_no_sighting() {
        assert!(sightings(&line("<...> DL1ABC JO62", Sub::Ft8, 14_074_000.0))[0].key == "DL1ABC");
        // a hash resolved is the call; one not yet heard is no caller
        assert_eq!(
            sightings(&line("DL1ABC <LY2BOS/P> -05", Sub::Ft8, 14_074_000.0))[0].key,
            "LY2BOS/P"
        );
        assert!(sightings(&line("DL1ABC <...> RR73", Sub::Ft8, 14_074_000.0)).is_empty());
        let mut r = Record::from_line(&line("CQ DL1ABC JO62", Sub::Ft8, 14_074_000.0)).unwrap();
        r.tele = Some(crate::wsjt::tele::Fix {
            scheme: crate::wsjt::tele::Scheme::Zachtek,
            channel: None,
            call: "DL1ABC".into(),
            grid: "JO62".into(),
            lat: None,
            lon: None,
            alt_m: 9000,
            temp_c: None,
            volt: None,
            speed_kn: None,
            gps: None,
            tracked: true,
            ext: None,
        });
        assert!(sightings(&r.to_line()).is_empty());
        assert!(sightings(r#"{"v":1,"mode":"ale"}"#).is_empty());
    }
}
