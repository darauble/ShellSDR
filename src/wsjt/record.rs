//! One decode as a line of the day file `<dir>/YYYY-MM-DD.ndjson` (spec
//! 71.6), marked `"mode":"wsjt"`. ShellSDR writes, DSQrust reads the same
//! lines. Balloon telemetry (`tele`) joins them in step 4.

use serde_json::Value;

use super::dials::{Dial, Sub};
use super::worker::Decode;
use super::{grid, msg};
use crate::dsc::record::TimeSource;
use crate::dsc::time::{iso_utc, parse_iso_utc};

/// The schema version of a line.
pub const VERSION: u64 = 1;

/// One decoded message with its reception.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The slot's start (UTC s).
    pub utc: i64,
    pub sub: Sub,
    pub dial_hz: f64,
    /// Tone 0 above the dial (Hz).
    pub af_hz: f64,
    pub snr_db: f64,
    pub dt_s: f64,
    pub drift_hz: Option<f64>,
    pub text: String,
    /// What the text says (FT8, FT4) or the WSPR message's fields.
    pub call: String,
    pub to: String,
    pub cq: bool,
    pub cq_to: String,
    pub grid: String,
    pub report: String,
    pub dbm: Option<i32>,
    /// Balloon telemetry this decode carried (spec 71.7).
    pub tele: Option<super::tele::Fix>,
    /// From the user's location to the locator (km).
    pub km: Option<f64>,
    /// The VFO (empty in DSQrust's audio).
    pub vfo: String,
    /// The user's location at reception.
    pub rx: Option<(f64, f64)>,
    /// The source label (`WSJT FT8 14074 kHz`).
    pub src: String,
    pub file: Option<String>,
    pub time_source: TimeSource,
}

fn round(x: f64, digits: i32) -> f64 {
    let k = 10f64.powi(digits);
    (x * k).round() / k
}

/// A JSON object written in the order its keys are put.
struct Obj(String);

impl Obj {
    fn new() -> Obj {
        Obj(String::from("{"))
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
    /// `json` as it is (an object written in its struct's field order).
    fn put_raw(&mut self, key: &str, json: &str) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        self.0
            .push_str(&serde_json::to_string(key).unwrap_or_default());
        self.0.push(':');
        self.0.push_str(json);
    }
    fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

impl Record {
    /// A decode of the slot starting at `utc`, on `dial`, through `vfo`;
    /// `rx` the user's location for the distance.
    pub fn from_decode(
        d: &Decode,
        dial: Dial,
        utc: i64,
        vfo: &str,
        rx: Option<(f64, f64)>,
    ) -> Record {
        let mut r = Record {
            utc,
            sub: dial.sub,
            dial_hz: dial.hz,
            // at the precision the line keeps
            af_hz: round(f64::from(d.af_hz), 1),
            snr_db: round(f64::from(d.snr_db), 0),
            dt_s: round(f64::from(d.dt_s), 2),
            drift_hz: d.drift_hz.map(|x| round(f64::from(x), 2)),
            text: d.text.trim().to_string(),
            call: String::new(),
            to: String::new(),
            cq: false,
            cq_to: String::new(),
            grid: String::new(),
            report: String::new(),
            dbm: None,
            tele: None,
            km: None,
            vfo: vfo.to_string(),
            rx,
            src: format!("WSJT {}", dial.name()),
            file: None,
            time_source: TimeSource::Wallclock,
        };
        match &d.wspr {
            Some(w) => {
                r.call = w.call.clone();
                r.grid = w.grid.clone();
                r.dbm = Some(w.dbm);
            }
            None => {
                let p = msg::parse(&r.text);
                r.call = p.call;
                r.to = p.to;
                r.cq = p.cq;
                r.cq_to = p.cq_to;
                r.grid = p.grid;
                r.report = p.report;
            }
        }
        r.km = r.distance().map(|k| round(k, 0));
        r
    }

    /// From the user's location to the locator (km).
    pub fn distance(&self) -> Option<f64> {
        let (la, lo) = self.rx?;
        let (gla, glo) = grid::to_lat_lon(&self.grid)?;
        Some(crate::dsc::geo::distance_km(la, lo, gla, glo))
    }

    /// The signal's frequency (Hz): the dial plus the tone.
    pub fn rf_hz(&self) -> f64 {
        self.dial_hz + self.af_hz
    }

    /// The NDJSON line (no line feed), keys in a fixed order.
    pub fn to_line(&self) -> String {
        let mut o = Obj::new();
        o.put("v", VERSION);
        o.put("mode", "wsjt");
        o.put("utc", iso_utc(self.utc));
        o.put("sub", self.sub.name());
        o.put("dial_hz", self.dial_hz.round() as u64);
        o.put("af_hz", round(self.af_hz, 1));
        o.put("snr", round(self.snr_db, 0));
        o.put("dt", round(self.dt_s, 2));
        if let Some(d) = self.drift_hz {
            o.put("drift", round(d, 2));
        }
        o.put("text", self.text.clone());
        for (k, v) in [("call", &self.call), ("to", &self.to)] {
            if !v.is_empty() {
                o.put(k, v.clone());
            }
        }
        if self.cq {
            o.put("cq", true);
        }
        for (k, v) in [
            ("cq_to", &self.cq_to),
            ("grid", &self.grid),
            ("report", &self.report),
        ] {
            if !v.is_empty() {
                o.put(k, v.clone());
            }
        }
        if let Some(d) = self.dbm {
            o.put("dbm", d);
        }
        if let Some(t) = &self.tele
            && let Ok(json) = serde_json::to_string(t)
        {
            o.put_raw("tele", &json);
        }
        if let Some(km) = self.km {
            o.put("km", round(km, 0));
        }
        if !self.vfo.is_empty() {
            o.put("vfo", self.vfo.clone());
        }
        if let Some((la, lo)) = self.rx {
            o.put("rx_lat", round(la, 4));
            o.put("rx_lon", round(lo, 4));
        }
        o.put("src", self.src.clone());
        if let Some(f) = &self.file {
            o.put("file", f.clone());
        }
        o.put("time_source", self.time_source.name());
        o.end()
    }

    /// A line back (None: not a WSJT line, or unreadable).
    pub fn from_line(line: &str) -> Option<Record> {
        let v: Value = serde_json::from_str(line).ok()?;
        if v.get("mode")?.as_str()? != "wsjt" {
            return None;
        }
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let f = |k: &str| v.get(k).and_then(Value::as_f64);
        let rx = f("rx_lat").zip(f("rx_lon"));
        Some(Record {
            utc: parse_iso_utc(v.get("utc")?.as_str()?)?,
            sub: Sub::parse(v.get("sub")?.as_str()?)?,
            dial_hz: f("dial_hz")?,
            af_hz: f("af_hz").unwrap_or(0.0),
            snr_db: f("snr").unwrap_or(0.0),
            dt_s: f("dt").unwrap_or(0.0),
            drift_hz: f("drift"),
            text: s("text"),
            call: s("call"),
            to: s("to"),
            cq: v.get("cq").and_then(Value::as_bool).unwrap_or(false),
            cq_to: s("cq_to"),
            grid: s("grid"),
            report: s("report"),
            dbm: v.get("dbm").and_then(Value::as_i64).map(|d| d as i32),
            tele: v
                .get("tele")
                .and_then(|t| serde_json::from_value(t.clone()).ok()),
            km: f("km"),
            vfo: s("vfo"),
            rx,
            src: s("src"),
            file: v.get("file").and_then(Value::as_str).map(str::to_string),
            time_source: match s("time_source").as_str() {
                "filename" => TimeSource::Filename,
                "mtime" => TimeSource::Mtime,
                _ => TimeSource::Wallclock,
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wsjt::worker::WsprFields;

    fn decode(text: &str, wspr: Option<WsprFields>) -> Decode {
        Decode {
            text: text.into(),
            af_hz: 1234.5,
            snr_db: -14.0,
            dt_s: 0.3,
            drift_hz: wspr.as_ref().map(|_| -1.0),
            wspr,
        }
    }

    // Vilnius, about 54.69 N 25.28 E
    const HOME: Option<(f64, f64)> = Some((54.69, 25.28));

    #[test]
    fn an_ft8_decode_is_parsed_and_measured() {
        let r = Record::from_decode(
            &decode("CQ DL1ABC JO62", None),
            Dial::new(14_074_000.0, Sub::Ft8),
            1_800_000_015,
            "Master",
            HOME,
        );
        assert_eq!(
            (r.call.as_str(), r.grid.as_str(), r.cq),
            ("DL1ABC", "JO62", true)
        );
        assert_eq!(r.src, "WSJT FT8 14074");
        let km = r.km.unwrap();
        assert!(
            (700.0..900.0).contains(&km),
            "Vilnius to JO62 (Berlin): {km}"
        );
        assert_eq!(r.rf_hz(), 14_075_234.5);
    }

    #[test]
    fn a_wspr_decode_takes_the_messages_fields() {
        let w = |kind, call: &str, grid: &str, dbm| WsprFields {
            kind,
            call: call.into(),
            grid: grid.into(),
            dbm,
        };
        let r = Record::from_decode(
            &decode("K1ABC FN42 37", Some(w(1, "K1ABC", "FN42", 37))),
            Dial::new(14_095_600.0, Sub::Wspr),
            1_800_000_000,
            "",
            None,
        );
        assert_eq!(
            (r.call.as_str(), r.grid.as_str(), r.dbm),
            ("K1ABC", "FN42", Some(37))
        );
        assert_eq!(r.drift_hz, Some(-1.0));
        let r = Record::from_decode(
            &decode("<LY2BOS> KO24ab 13", Some(w(3, "LY2BOS", "KO24ab", 13))),
            Dial::new(14_095_600.0, Sub::Wspr),
            0,
            "",
            None,
        );
        assert_eq!((r.call.as_str(), r.grid.as_str()), ("LY2BOS", "KO24ab"));
    }

    #[test]
    fn a_line_round_trips_and_starts_with_the_common_keys() {
        let mut r = Record::from_decode(
            &decode("OH2XYZ DL1ABC -12", None),
            Dial::new(7_074_000.0, Sub::Ft8),
            1_800_000_030,
            "VFO 2",
            HOME,
        );
        r.file = Some("rec.wav".into());
        r.time_source = TimeSource::Filename;
        let line = r.to_line();
        assert!(line.starts_with(r#"{"v":1,"mode":"wsjt","utc":"#), "{line}");
        assert_eq!(Record::from_line(&line), Some(r));
        assert_eq!(Record::from_line(r#"{"v":1,"mode":"ale"}"#), None);
        assert_eq!(Record::from_line("not json"), None);
    }
}
