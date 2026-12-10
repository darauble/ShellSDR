//! HFDL in the Regulars view (SPECIFICATION.md 61): a day-file line as the
//! sighting of the aircraft that sent it (`ac:` and its ICAO address, else
//! its registration) or of the ground station that sent it (`gs:` and its
//! name). One summary per day holds both; the view shows one kind at a time
//! (`RegularsBook::set_scope`).

use crate::regulars::Sighting;
use serde_json::Value;

/// The scope prefix of aircraft.
pub const AIRCRAFT: &str = "ac:";
/// The scope prefix of ground stations.
pub const GROUND: &str = "gs:";

/// The sightings of a day-file line: a downlink is its aircraft's, an
/// uplink or a squitter its ground station's. A downlink of an aircraft
/// known only by its logon number is left out (the number is reused).
pub fn sightings(line: &str) -> Vec<Sighting> {
    let Some(o) = crate::hfdl::msg::valid_line(line) else {
        return Vec::new();
    };
    let s = |k: &str| {
        o.get(k)
            .and_then(Value::as_str)
            .filter(|x| !x.trim().is_empty())
    };
    let Some(utc) = s("utc").and_then(crate::hfdl::msg::parse_iso_utc_ms) else {
        return Vec::new();
    };
    let offset = s("off")
        .and_then(crate::dsc::store::ndjson::parse_offset)
        .unwrap_or(0);
    let khz = o.get("freq").and_then(Value::as_f64);
    let lat_lon = |v: &Value| Some((v.get("lat")?.as_f64()?, v.get("lon")?.as_f64()?));
    let gs_name = o
        .get("gs_st")
        .and_then(|g| g.get("name"))
        .and_then(Value::as_str)
        .map(str::to_string);
    let sighting = |key: String, pos, tags| Sighting {
        key,
        utc: utc.floor() as i64,
        offset,
        khz,
        pos,
        tags,
    };
    if s("dir") == Some("down") {
        let reg = s("reg").map(str::to_string).or_else(|| {
            o.get("acft")
                .and_then(|a| a.get("reg"))
                .and_then(Value::as_str)
                .map(str::to_string)
        });
        let id = s("icao")
            .map(str::to_ascii_uppercase)
            .or_else(|| reg.clone());
        let Some(id) = id else {
            return Vec::new();
        };
        let mut tags = Vec::new();
        let mut tag = |k: &str, v: Option<&str>| {
            if let Some(v) = v.map(str::trim).filter(|v| !v.is_empty()) {
                tags.push(format!("{k}:{v}"));
            }
        };
        tag("reg", reg.as_deref());
        tag("flight", s("flight"));
        let acft = o.get("acft");
        let a = |k: &str| acft.and_then(|a| a.get(k)).and_then(Value::as_str);
        tag("type", a("icao_type").or(a("type")));
        tag("op", a("operator").or(a("airline")));
        tag("gs", gs_name.as_deref());
        tag("sev", s("sev"));
        let route = o.get("route");
        let ap = |k: &str| {
            route
                .and_then(|r| r.get(k))
                .and_then(|a| a.get("icao").or(a.get("iata")))
                .and_then(Value::as_str)
        };
        if let (Some(from), Some(to)) = (ap("orig"), ap("dest")) {
            tag("route", Some(&format!("{from}-{to}")));
        }
        let pos = o.get("pos").and_then(lat_lon);
        return vec![sighting(format!("{AIRCRAFT}{id}"), pos, tags)];
    }
    // an uplink or a squitter: the ground station sent it
    let Some(name) = gs_name else {
        return Vec::new();
    };
    let pos = o.get("gs_st").and_then(lat_lon);
    let kind = if s("kind") == Some("squitter") {
        "squitter"
    } else {
        "uplink"
    };
    vec![sighting(
        format!("{GROUND}{name}"),
        pos,
        vec![format!("sent:{kind}")],
    )]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_downlink_is_its_aircrafts_and_an_uplink_its_stations() {
        let down = r#"{"v":1,"kind":"lpdu","utc":"2026-12-08T10:41:22.250Z","off":"+02:00","freq":8942,"dir":"down","gs":1,"ac":5,"icao":"3c6444","reg":"D-AIMB","flight":"LH400","pos":{"lat":55.1,"lon":20.2,"src":"adsc"},"gs_st":{"name":"Shannon, Ireland","lat":52.7,"lon":-8.9},"acft":{"icao_type":"A388","operator":"Lufthansa"},"route":{"src":"hexdb","orig":{"icao":"EDDF"},"dest":{"icao":"KJFK"}},"sev":"routine","pdu":"00"}"#;
        let v = sightings(down);
        assert_eq!(v.len(), 1);
        let a = &v[0];
        assert_eq!(a.key, "ac:3C6444");
        assert_eq!(
            (a.offset, a.khz, a.pos),
            (7200, Some(8942.0), Some((55.1, 20.2)))
        );
        for t in [
            "reg:D-AIMB",
            "flight:LH400",
            "type:A388",
            "op:Lufthansa",
            "gs:Shannon, Ireland",
            "route:EDDF-KJFK",
        ] {
            assert!(a.tags.contains(&t.to_string()), "{t}: {:?}", a.tags);
        }
        let up = r#"{"v":1,"kind":"squitter","utc":"2026-12-08T10:41:22Z","off":"+02:00","freq":8942,"gs":1,"gs_st":{"name":"Shannon, Ireland","lat":52.7,"lon":-8.9},"sev":"link","pdu":"00"}"#;
        let g = &sightings(up)[0];
        assert_eq!(g.key, "gs:Shannon, Ireland");
        assert_eq!(g.pos, Some((52.7, -8.9)));
        assert_eq!(g.tags, ["sent:squitter"]);
        // a downlink with only the logon number
        let anon = r#"{"v":1,"kind":"lpdu","utc":"2026-12-08T10:41:22Z","off":"+02:00","freq":8942,"dir":"down","ac":5,"sev":"link","pdu":"00"}"#;
        assert!(sightings(anon).is_empty());
        assert!(sightings("{}").is_empty());
    }
}
