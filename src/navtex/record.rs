//! A received message or free text as stored (spec 34.4): one NDJSON line
//! in the day file, and the subjects of the NAVTEX header.

use serde_json::Value;

use super::frame::{Frame, Kind};
use super::identify::About;
use super::stations::{How, Station};
use crate::dsc::record::TimeSource;

/// The schema version of a line.
pub const VERSION: u64 = 1;

/// The subject of B2 (NAVTEX Manual; fldigi's list).
pub fn subject(b2: Option<char>) -> &'static str {
    match b2 {
        Some('A') => "Navigational warning",
        Some('B') => "Meteorological warning",
        Some('C') => "Ice report",
        Some('D') => "Search and rescue, piracy",
        Some('E') => "Meteorological forecast",
        Some('F') => "Pilot service",
        Some('G') => "AIS",
        Some('H') => "LORAN",
        Some('I') => "Spare",
        Some('J') => "SATNAV",
        Some('K') => "Other navaid",
        Some('L') => "Navigational warning (more)",
        Some('T') => "Test (UK)",
        Some('V') => "Notice to fishermen (US)",
        Some('W') => "Environmental (US)",
        Some('X') | Some('Y') => "Special service",
        Some('Z') => "No message on hand",
        Some(_) => "Unknown subject",
        None => "Subject unreadable",
    }
}

/// The subjects a ship's receiver cannot refuse: A, B, D, L.
pub fn is_safety(b2: Option<char>) -> bool {
    matches!(b2, Some('A' | 'B' | 'D' | 'L'))
}

/// Search and rescue: raises an alert.
pub fn is_sar(b2: Option<char>) -> bool {
    b2 == Some('D')
}

/// The station a record came from, as resolved at reception.
#[derive(Debug, Clone, PartialEq)]
pub struct StationRef {
    pub name: String,
    pub country: String,
    pub call: String,
    pub lat: f64,
    pub lon: f64,
    /// From the user's location, when known.
    pub km: Option<f64>,
    pub how: How,
    /// Why it was taken (0.4.44; empty: not told).
    pub why: String,
}

impl StationRef {
    pub fn new(s: &Station, how: How, loc: Option<(f64, f64)>) -> Self {
        Self {
            name: s.name.clone(),
            country: s.country.clone(),
            call: s.call.clone(),
            lat: s.lat,
            lon: s.lon,
            // as stored: to 0.1 km
            km: loc.map(|(la, lo)| round(crate::dsc::geo::distance_km(la, lo, s.lat, s.lon), 1)),
            how,
            why: String::new(),
        }
    }
}

/// One message or free text.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The start and the last character (UTC s).
    pub utc: i64,
    pub end: i64,
    /// The VFO frequency (kHz).
    pub khz: f64,
    pub kind: Kind,
    pub id: String,
    pub b1: Option<char>,
    pub b2: Option<char>,
    pub nr: Option<u8>,
    pub complete: bool,
    pub text: String,
    pub de: Option<String>,
    pub title: Option<String>,
    pub st: Option<StationRef>,
    /// What the text is about: the middle of its positions or places
    /// (0.4.44).
    pub about: Option<About>,
    /// The user's location at reception.
    pub rx: Option<(f64, f64)>,
    /// The source label (`NAVTEX 518.0 kHz`).
    pub src: String,
    /// The recording it was played from.
    pub file: Option<String>,
    pub time_source: TimeSource,
}

fn time_source_from(s: &str) -> TimeSource {
    match s {
        "filename" => TimeSource::Filename,
        "mtime" => TimeSource::Mtime,
        _ => TimeSource::Wallclock,
    }
}

/// A JSON object written in the given key order.
struct Line(String);

impl Line {
    fn new() -> Self {
        Line(String::from("{"))
    }
    fn put(&mut self, key: &str, v: impl Into<Value>) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        self.0
            .push_str(&serde_json::to_string(key).unwrap_or_default());
        self.0.push(':');
        self.0
            .push_str(&serde_json::to_string(&v.into()).unwrap_or_default());
    }
    fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

fn round(x: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (x * k).round() / k
}

impl Record {
    /// A closed frame as a record.
    pub fn from_frame(f: &Frame, khz: f64, src: &str, time_source: TimeSource) -> Self {
        Self {
            utc: f.start.floor() as i64,
            end: f.end.floor() as i64,
            khz,
            kind: f.kind,
            id: f.id.clone(),
            b1: f.b1,
            b2: f.b2,
            nr: f.nr,
            complete: f.complete,
            text: f.text.clone(),
            de: f.de.clone(),
            title: f.title.clone(),
            st: None,
            about: None,
            rx: None,
            src: src.to_string(),
            file: None,
            time_source,
        }
    }

    /// Characters shown as `*`.
    pub fn lost(&self) -> usize {
        self.text.chars().filter(|&c| c == '*').count()
    }

    /// Characters other than white space.
    pub fn chars(&self) -> usize {
        self.text.chars().filter(|c| !c.is_whitespace()).count()
    }

    /// The share of unreadable characters, percent.
    pub fn lost_pct(&self) -> f64 {
        let n = self.chars();
        if n == 0 {
            0.0
        } else {
            100.0 * self.lost() as f64 / n as f64
        }
    }

    /// The key repeats share: frequency and B1 B2 B3 B4 (None: never
    /// merged: free text, serial 00, an unreadable header).
    pub fn repeat_key(&self) -> Option<(u64, String)> {
        let readable = self.b1.is_some() && self.b2.is_some() && self.nr.is_some_and(|n| n != 0);
        (self.kind == Kind::Message && readable)
            .then(|| ((self.khz * 10.0).round() as u64, self.id.clone()))
    }

    /// The NDJSON line (no line feed).
    pub fn to_line(&self) -> String {
        let mut l = Line::new();
        l.put("v", VERSION);
        l.put("utc", crate::dsc::time::iso_utc(self.utc));
        l.put("end", crate::dsc::time::iso_utc(self.end));
        l.put("khz", self.khz);
        l.put(
            "kind",
            match self.kind {
                Kind::Message => "msg",
                Kind::Text => "text",
            },
        );
        if self.kind == Kind::Message {
            l.put("id", self.id.clone());
            l.put("b1", self.b1.map(String::from));
            l.put("b2", self.b2.map(String::from));
            l.put("nr", self.nr.map(u64::from));
            l.put("complete", self.complete);
        }
        l.put("lost", self.lost() as u64);
        l.put("chars", self.chars() as u64);
        if let Some(d) = &self.de {
            l.put("de", d.clone());
        }
        if let Some(t) = &self.title {
            l.put("title", t.clone());
        }
        if let Some(s) = &self.st {
            let mut o = serde_json::Map::new();
            o.insert("name".into(), s.name.clone().into());
            o.insert("country".into(), s.country.clone().into());
            if !s.call.is_empty() {
                o.insert("call".into(), s.call.clone().into());
            }
            o.insert("lat".into(), round(s.lat, 4).into());
            o.insert("lon".into(), round(s.lon, 4).into());
            if let Some(km) = s.km {
                o.insert("km".into(), round(km, 1).into());
            }
            o.insert("how".into(), s.how.name().into());
            if !s.why.is_empty() {
                o.insert("why".into(), s.why.clone().into());
            }
            l.put("st", Value::Object(o));
        }
        if let Some(a) = &self.about {
            let mut o = serde_json::Map::new();
            if let Some(n) = &a.name {
                o.insert("name".into(), n.clone().into());
            }
            o.insert("lat".into(), round(a.pos.0, 4).into());
            o.insert("lon".into(), round(a.pos.1, 4).into());
            l.put("about", Value::Object(o));
        }
        if let Some((la, lo)) = self.rx {
            l.put(
                "rx",
                serde_json::json!({"lat": round(la, 6), "lon": round(lo, 6)}),
            );
        }
        l.put("src", self.src.clone());
        if let Some(f) = &self.file {
            l.put("file", f.clone());
            l.put("time_source", self.time_source.name());
        }
        l.put("text", self.text.clone());
        l.end()
    }

    /// A record from its line; None for a line that is not one.
    pub fn from_line(line: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(line).ok()?;
        // another mode's line (RTTY's, 0.4.33) in a shared folder
        if v.get("mode").is_some() {
            return None;
        }
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let ch = |k: &str| s(k).and_then(|x| x.chars().next());
        let kind = match v.get("kind")?.as_str()? {
            "msg" => Kind::Message,
            "text" => Kind::Text,
            _ => return None,
        };
        let st = v.get("st").and_then(|o| {
            Some(StationRef {
                name: o.get("name")?.as_str()?.to_string(),
                country: o
                    .get("country")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .into(),
                call: o.get("call").and_then(Value::as_str).unwrap_or("").into(),
                lat: o.get("lat")?.as_f64()?,
                lon: o.get("lon")?.as_f64()?,
                km: o.get("km").and_then(Value::as_f64),
                how: How::from_name(o.get("how").and_then(Value::as_str).unwrap_or(""))
                    .unwrap_or(How::Letter),
                why: o.get("why").and_then(Value::as_str).unwrap_or("").into(),
            })
        });
        let about = v.get("about").and_then(|o| {
            Some(About {
                pos: (o.get("lat")?.as_f64()?, o.get("lon")?.as_f64()?),
                name: o.get("name").and_then(Value::as_str).map(str::to_string),
            })
        });
        let rx = v
            .get("rx")
            .and_then(|o| Some((o.get("lat")?.as_f64()?, o.get("lon")?.as_f64()?)));
        Some(Self {
            utc: crate::dsc::time::parse_iso_utc(&s("utc")?)?,
            end: s("end")
                .and_then(|e| crate::dsc::time::parse_iso_utc(&e))
                .unwrap_or(0),
            khz: v.get("khz").and_then(Value::as_f64).unwrap_or(0.0),
            kind,
            id: s("id").unwrap_or_default(),
            b1: ch("b1"),
            b2: ch("b2"),
            nr: v.get("nr").and_then(Value::as_u64).map(|n| n.min(99) as u8),
            complete: v.get("complete").and_then(Value::as_bool).unwrap_or(false),
            text: s("text").unwrap_or_default(),
            de: s("de"),
            title: s("title"),
            st,
            about,
            rx,
            src: s("src").unwrap_or_default(),
            file: s("file"),
            time_source: time_source_from(&s("time_source").unwrap_or_default()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg() -> Record {
        Record {
            utc: 1_795_600_000,
            end: 1_795_600_090,
            khz: 518.0,
            kind: Kind::Message,
            id: "UA12".into(),
            b1: Some('U'),
            b2: Some('A'),
            nr: Some(12),
            complete: true,
            text: "TALLINN NAV WARNING 12\nWRECK *N POSITION\n".into(),
            de: None,
            title: None,
            st: Some(StationRef {
                name: "Tallinn".into(),
                country: "Estonia".into(),
                call: "ESA".into(),
                lat: 59.5,
                lon: 24.5,
                km: Some(540.25),
                how: How::Letter,
                why: "named in the text".into(),
            }),
            about: Some(About {
                pos: (59.5, 24.6),
                name: Some("TALLINN BAY".into()),
            }),
            rx: Some((54.687, 25.28)),
            src: "NAVTEX 518.0 kHz".into(),
            file: None,
            time_source: TimeSource::Wallclock,
        }
    }

    #[test]
    fn a_line_reads_back_as_written() {
        let r = msg();
        let line = r.to_line();
        assert!(line.starts_with(r#"{"v":1,"utc":"2026-11-25T"#), "{line}");
        assert!(
            line.contains(
                r#""id":"UA12","b1":"U","b2":"A","nr":12,"complete":true,"lost":1,"chars":34"#
            ),
            "{line}"
        );
        assert!(line.contains(r#""km":540.3"#), "{line}");
        let mut back = Record::from_line(&line).unwrap();
        assert_eq!(back.st.as_ref().unwrap().km, Some(540.3));
        back.st.as_mut().unwrap().km = Some(540.25);
        assert_eq!(back, r);
        assert!(Record::from_line("{\"v\":1}").is_none());
        assert!(Record::from_line("not json").is_none());
    }

    #[test]
    fn free_text_has_no_header_fields() {
        let mut r = msg();
        r.kind = Kind::Text;
        r.id.clear();
        r.b1 = None;
        r.b2 = None;
        r.nr = None;
        r.complete = false;
        r.de = Some("SVO".into());
        r.title = Some("NW PRESS".into());
        r.file = Some("rec.wav".into());
        r.time_source = TimeSource::Filename;
        let line = r.to_line();
        assert!(!line.contains("\"b1\""), "{line}");
        assert!(line.contains(r#""de":"SVO","title":"NW PRESS""#), "{line}");
        assert_eq!(
            Record::from_line(&line).unwrap().time_source,
            TimeSource::Filename
        );
    }

    #[test]
    fn repeats_share_a_key_except_serial_00_and_free_text() {
        let r = msg();
        assert_eq!(r.repeat_key(), Some((5180, "UA12".into())));
        let mut z = msg();
        z.nr = Some(0);
        assert_eq!(z.repeat_key(), None);
        let mut u = msg();
        u.b2 = None;
        assert_eq!(u.repeat_key(), None);
    }

    #[test]
    fn subjects_and_safety() {
        assert_eq!(subject(Some('D')), "Search and rescue, piracy");
        assert!(is_safety(Some('L')) && !is_safety(Some('E')));
        assert!(is_sar(Some('D')));
        assert!((msg().lost_pct() - 100.0 / 34.0).abs() < 1e-9);
    }
}
