//! DSC in the Regulars view (SPECIFICATION.md 61): a day-file line as the
//! calling station's sighting.

use crate::regulars::Sighting;

/// The sighting of a day-file line: the calling station (its MMSI) with the
/// channel, its position as known at reception and the tags the detail
/// shows (`name:`, `country:`, `kind:`, `cat:`, `sev:`, `to:`). A call whose
/// error check failed is left out: a garbled MMSI would count as a station.
pub fn sightings(line: &str) -> Vec<Sighting> {
    let Some(r) = crate::dsc::store::ndjson::from_line(line) else {
        return Vec::new();
    };
    let m = &r.message;
    let Some(from) = m.from.as_ref().filter(|_| m.ecc.ok) else {
        return Vec::new();
    };
    let row = crate::dsc::presentation::list_row(&r);
    let mut tags = vec![
        format!("kind:{}", from.kind.name()),
        format!("sev:{}", row.severity),
    ];
    if row.category != crate::dsc::presentation::PLACEHOLDER {
        tags.push(format!("cat:{}", row.category));
    }
    if let Some(to) = &m.to {
        tags.push(format!("to:{}", to.digits));
    }
    let st = r.from_st.as_ref();
    if let Some(n) = st
        .and_then(|s| s.name.as_ref())
        .filter(|n| !n.trim().is_empty())
    {
        tags.push(format!("name:{}", n.trim()));
    }
    if let Some(c) = st
        .and_then(|s| s.country.as_ref())
        .filter(|c| !c.trim().is_empty())
    {
        tags.push(format!("country:{}", c.trim()));
    }
    vec![Sighting {
        key: from.digits.clone(),
        utc: r.utc,
        offset: r.offset,
        khz: r
            .source_label
            .as_deref()
            .and_then(|l| l.split_whitespace().next())
            .and_then(|k| k.parse().ok()),
        pos: st.and_then(|s| s.position).map(|p| (p.lat, p.lon)),
        tags,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsc::enrich::samples;
    use crate::dsc::record::{Record, StationInfo, TimeSource};

    #[test]
    fn a_call_is_its_callers_sighting() {
        let mut r = Record::new(
            samples::SAFETY.to_vec(),
            1_792_497_600,
            7200,
            TimeSource::Wallclock,
        );
        r.source_label = Some("8414.5 kHz".into());
        r.from_st = Some(StationInfo {
            name: Some("KLAIPEDA RADIO".into()),
            country: Some("Lithuania".into()),
            ..StationInfo::default()
        });
        let line = crate::dsc::store::ndjson::to_line(&r);
        let v = sightings(&line);
        assert_eq!(v.len(), 1, "{line}");
        let s = &v[0];
        assert_eq!(s.key, r.message.from.as_ref().unwrap().digits);
        assert_eq!(s.khz, Some(8414.5));
        assert!(s.tags.contains(&"name:KLAIPEDA RADIO".to_string()));
        assert!(s.tags.contains(&"country:Lithuania".to_string()));
        assert!(s.tags.iter().any(|t| t.starts_with("cat:")));
        assert!(sightings("not a record").is_empty());
    }

    #[test]
    fn a_call_with_a_bad_ecc_is_not_counted() {
        let mut sym = samples::SAFETY.to_vec();
        let last = sym.len() - 1;
        sym[last] ^= 1;
        let r = Record::new(sym, 1_792_497_600, 0, TimeSource::Wallclock);
        assert!(!r.message.ecc.ok);
        assert!(sightings(&crate::dsc::store::ndjson::to_line(&r)).is_empty());
    }
}
