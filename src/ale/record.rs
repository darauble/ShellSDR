//! One ALE call as a line of the day file `<dir>/YYYY-MM-DD.ndjson`
//! (spec 60.4, 60.9-3), marked `"mode":"ale"`. ShellSDR and DSQrust write
//! and read the same lines.

use serde_json::Value;

use super::call::{Call, Kind, Lqa};
use crate::dsc::record::TimeSource;

/// The schema version of a line.
pub const VERSION: u64 = 1;

/// Who an address is, as the lists said when the line was written (step
/// 4 fills it; re-resolved when read).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StationRef {
    pub address: String,
    /// The network (the list's name).
    pub net: String,
    pub who: String,
    pub place: String,
    pub pos: Option<(f64, f64)>,
    /// From the user's location, km.
    pub km: Option<f64>,
    /// The distance is approximate (a call sign's country, a hub).
    pub approx: bool,
}

/// One call with its reception.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// The first word's start and the last word's end (UTC s).
    pub utc: i64,
    pub end: i64,
    /// The channel's dial frequency, kHz.
    pub khz: f64,
    /// The VFO it came through (empty in DSQrust's audio).
    pub vfo: String,
    pub kind: Kind,
    pub from: String,
    pub twas: bool,
    pub to: Vec<String>,
    pub amd: Vec<String>,
    pub dtm: Option<String>,
    pub lqa: Option<Lqa>,
    pub cmds: Vec<String>,
    pub words: Vec<String>,
    pub received: u32,
    pub corrected: u32,
    pub lost: u32,
    pub snr_db: f32,
    pub from_st: Option<StationRef>,
    pub to_st: Vec<StationRef>,
    /// The user's location at reception.
    pub rx: Option<(f64, f64)>,
    /// The source label (`ALE 11226.0 kHz`).
    pub src: String,
    /// The recording it was played from.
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

    fn raw(&mut self, key: &str, json: &str) {
        if self.0.len() > 1 {
            self.0.push(',');
        }
        self.0
            .push_str(&serde_json::to_string(key).unwrap_or_default());
        self.0.push(':');
        self.0.push_str(json);
    }

    fn put(&mut self, key: &str, v: impl Into<Value>) {
        let s = serde_json::to_string(&v.into()).unwrap_or_default();
        self.raw(key, &s);
    }

    fn end(mut self) -> String {
        self.0.push('}');
        self.0
    }
}

fn station_json(s: &StationRef) -> String {
    let mut o = Obj::new();
    o.put("address", s.address.clone());
    for (k, v) in [("net", &s.net), ("who", &s.who), ("place", &s.place)] {
        if !v.is_empty() {
            o.put(k, v.clone());
        }
    }
    if let Some((la, lo)) = s.pos {
        o.put("lat", round(la, 4));
        o.put("lon", round(lo, 4));
    }
    if let Some(km) = s.km {
        o.put("km", round(km, 0));
    }
    if s.approx {
        o.put("approx", true);
    }
    o.end()
}

fn station_from(v: &Value) -> Option<StationRef> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let pos = v
        .get("lat")
        .and_then(Value::as_f64)
        .zip(v.get("lon").and_then(Value::as_f64));
    Some(StationRef {
        address: v.get("address")?.as_str()?.to_string(),
        net: s("net"),
        who: s("who"),
        place: s("place"),
        pos,
        km: v.get("km").and_then(Value::as_f64),
        approx: v.get("approx").and_then(Value::as_bool).unwrap_or(false),
    })
}

impl Record {
    /// A call as a record; `utc0` is the UTC of the receiver's sample 0
    /// and `rate` its sample rate.
    pub fn from_call(c: &Call, utc0: f64, rate: f64, khz: f64, vfo: &str, src: &str) -> Record {
        let t = |s: u64| (utc0 + s as f64 / rate).floor() as i64;
        Record {
            utc: t(c.start),
            end: t(c.end),
            khz,
            vfo: vfo.to_string(),
            kind: c.kind,
            from: c.from.clone(),
            twas: c.twas,
            to: c.to.clone(),
            amd: c.amd.clone(),
            dtm: c.dtm.clone(),
            lqa: c.lqa,
            cmds: c.cmds.clone(),
            words: c.words.clone(),
            received: c.received,
            corrected: c.corrected,
            lost: c.lost,
            snr_db: c.snr_db,
            from_st: None,
            to_st: Vec::new(),
            rx: None,
            src: src.to_string(),
            file: None,
            time_source: TimeSource::Wallclock,
        }
    }

    /// The NDJSON line (no line feed), keys in a fixed order.
    pub fn to_line(&self) -> String {
        let mut o = Obj::new();
        o.put("v", VERSION);
        o.put("mode", "ale");
        o.put("utc", crate::dsc::time::iso_utc(self.utc));
        o.put("end", crate::dsc::time::iso_utc(self.end));
        o.put("khz", round(self.khz, 3));
        if !self.vfo.is_empty() {
            o.put("vfo", self.vfo.clone());
        }
        o.put("kind", self.kind.name());
        o.put("from", self.from.clone());
        if self.twas {
            o.put("twas", true);
        }
        if !self.to.is_empty() {
            o.put("to", self.to.clone());
        }
        if !self.amd.is_empty() {
            o.put("amd", self.amd.clone());
        }
        if let Some(d) = &self.dtm {
            o.put("dtm", d.clone());
        }
        if let Some(l) = &self.lqa {
            let mut q = Obj::new();
            q.put("reply", l.reply);
            q.put("mp", l.mp);
            q.put("sinad", l.sinad);
            q.put("ber", l.ber);
            o.raw("lqa", &q.end());
        }
        if !self.cmds.is_empty() {
            o.put("cmds", self.cmds.clone());
        }
        o.put("received", self.received);
        o.put("corrected", self.corrected);
        o.put("lost", self.lost);
        o.put("snr", round(f64::from(self.snr_db), 1));
        if let Some(s) = &self.from_st {
            o.raw("from_st", &station_json(s));
        }
        if !self.to_st.is_empty() {
            let list: Vec<String> = self.to_st.iter().map(station_json).collect();
            o.raw("to_st", &format!("[{}]", list.join(",")));
        }
        if let Some((la, lo)) = self.rx {
            let mut q = Obj::new();
            q.put("lat", round(la, 6));
            q.put("lon", round(lo, 6));
            o.raw("rx", &q.end());
        }
        o.put("src", self.src.clone());
        if let Some(f) = &self.file {
            o.put("file", f.clone());
            o.put("time_source", self.time_source.name());
        }
        o.put("words", self.words.clone());
        o.end()
    }

    /// A record from its line; `None` for a line that is not ALE's.
    pub fn from_line(line: &str) -> Option<Record> {
        let v: Value = serde_json::from_str(line).ok()?;
        if v.get("mode")?.as_str()? != "ale" {
            return None;
        }
        let s = |k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
        let strings = |k: &str| -> Vec<String> {
            v.get(k)
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0) as u32;
        let lqa = v.get("lqa").map(|l| {
            let f = |k: &str| l.get(k).and_then(Value::as_u64).map(|x| x.min(31) as u8);
            Lqa {
                reply: l.get("reply").and_then(Value::as_bool).unwrap_or(false),
                mp: f("mp"),
                sinad: f("sinad"),
                ber: f("ber"),
            }
        });
        let time_source = match s("time_source").as_deref() {
            Some("filename") => TimeSource::Filename,
            Some("mtime") => TimeSource::Mtime,
            _ => TimeSource::Wallclock,
        };
        Some(Record {
            utc: crate::dsc::time::parse_iso_utc(&s("utc")?)?,
            end: s("end")
                .and_then(|e| crate::dsc::time::parse_iso_utc(&e))
                .unwrap_or(0),
            khz: v.get("khz").and_then(Value::as_f64).unwrap_or(0.0),
            vfo: s("vfo").unwrap_or_default(),
            kind: Kind::from_name(&s("kind")?)?,
            from: s("from").unwrap_or_default(),
            twas: v.get("twas").and_then(Value::as_bool).unwrap_or(false),
            to: strings("to"),
            amd: strings("amd"),
            dtm: s("dtm"),
            lqa,
            cmds: strings("cmds"),
            words: strings("words"),
            received: n("received"),
            corrected: n("corrected"),
            lost: n("lost"),
            snr_db: v.get("snr").and_then(Value::as_f64).unwrap_or(0.0) as f32,
            from_st: v.get("from_st").and_then(station_from),
            to_st: v
                .get("to_st")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(station_from).collect())
                .unwrap_or_default(),
            rx: v
                .get("rx")
                .and_then(|o| Some((o.get("lat")?.as_f64()?, o.get("lon")?.as_f64()?))),
            src: s("src").unwrap_or_default(),
            file: s("file"),
            time_source,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A record with every field set (also for the Regulars tests).
    pub(crate) fn rec() -> Record {
        Record {
            utc: 1_796_728_753,
            end: 1_796_728_761,
            khz: 11226.0,
            vfo: "ALE 11M".into(),
            kind: Kind::Amd,
            from: "XYZ1".into(),
            twas: false,
            to: vec!["ABC".into(), "@?@".into()],
            amd: vec!["QSL? 73 DE XYZ1".into()],
            dtm: Some("WE SAW".into()),
            lqa: Some(Lqa {
                reply: true,
                mp: None,
                sinad: Some(17),
                ber: Some(3),
            }),
            cmds: vec!["CMD 66a1b2".into()],
            words: vec!["TO ABC".into(), "CMD QSL".into(), "TIS XYZ".into()],
            received: 10,
            corrected: 1,
            lost: 2,
            snr_db: 14.25,
            from_st: Some(StationRef {
                address: "XYZ1".into(),
                net: "HFGCS".into(),
                who: "HFGCS Lajes".into(),
                place: "Lajes Field, Azores".into(),
                pos: Some((38.76, -27.09)),
                km: Some(3870.4),
                approx: false,
            }),
            to_st: vec![StationRef {
                address: "ABC".into(),
                km: Some(1100.0),
                approx: true,
                ..StationRef::default()
            }],
            rx: Some((54.687, 25.28)),
            src: "ALE 11226.0 kHz".into(),
            file: Some("rec.wav".into()),
            time_source: TimeSource::Filename,
        }
    }

    #[test]
    fn a_line_reads_back_as_written() {
        let r = rec();
        let line = r.to_line();
        assert!(
            line.starts_with(r#"{"v":1,"mode":"ale","utc":"2026-12-08T11:19:13Z""#),
            "{line}"
        );
        assert!(
            line.contains(r#""kind":"AMD","from":"XYZ1","to":["ABC","@?@"]"#),
            "{line}"
        );
        assert!(
            line.contains(r#""lqa":{"reply":true,"mp":null,"sinad":17,"ber":3}"#),
            "{line}"
        );
        assert!(
            line.contains(r#""snr":14.3"#) && line.contains(r#""km":3870.0"#),
            "{line}"
        );
        let mut back = Record::from_line(&line).unwrap();
        assert_eq!(back.snr_db, 14.3);
        back.snr_db = 14.25;
        back.from_st.as_mut().unwrap().km = Some(3870.4);
        assert_eq!(back, r);
    }

    #[test]
    fn other_lines_are_not_ale() {
        assert!(
            Record::from_line(r#"{"v":1,"mode":"rtty","utc":"2026-12-08T11:19:13Z"}"#).is_none()
        );
        assert!(Record::from_line(r#"{"v":1,"kind":"msg"}"#).is_none());
        assert!(Record::from_line("not json").is_none());
    }

    #[test]
    fn a_plain_sounding_writes_few_keys() {
        let c = Call {
            kind: Kind::Sound,
            start: 8000,
            end: 8000 * 9,
            from: "PLA".into(),
            twas: true,
            to: vec![],
            amd: vec![],
            dtm: None,
            lqa: None,
            cmds: vec![],
            words: vec!["TWAS PLA".into()],
            received: 20,
            corrected: 0,
            lost: 0,
            snr_db: 17.0,
        };
        let r = Record::from_call(&c, 1_796_728_752.5, 8000.0, 11226.0, "", "ALE 11226.0 kHz");
        assert_eq!((r.utc, r.end), (1_796_728_753, 1_796_728_761));
        let line = r.to_line();
        assert!(
            !line.contains("\"to\"") && !line.contains("\"vfo\""),
            "{line}"
        );
        assert!(line.contains(r#""from":"PLA","twas":true"#), "{line}");
        assert_eq!(Record::from_line(&line).unwrap(), r);
    }
}
