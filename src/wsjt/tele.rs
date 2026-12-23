//! WSPR balloon telemetry (spec 71.7, the formulas of 71.12; written from
//! the published facts, no code taken from Traquito's AGPL `WsprEncoded`).
//!
//! - **U4B / Traquito basic**: a type 1 message whose callsign is `0`, `1`
//!   or `Q`, a base-36 character, a digit and three letters. With the band,
//!   the lane (the tone's 40 Hz band in the 200 Hz window) and the start
//!   minute it names a **channel** (0–599); callsign, locator and power
//!   carry the 5th and 6th locator characters, altitude, temperature,
//!   voltage, speed and a GPS bit. It comes 2 minutes after the flight's
//!   regular message (its call and 4-character locator) in the same lane.
//! - **Traquito extended** (type bit 0, spec 71.19): callsign (without its
//!   1st and 3rd characters, the channel's id), locator and power are one
//!   number, `C = call value · 615 600 + locator-and-power value` (the two
//!   halves basic telemetry reads apart); its digits, least significant
//!   first: the type bit (radix 2), a reserved field (4, must be 0), the
//!   kind (16: 0 user-defined, 1 Tracker, 2 GPS, 15 vendor), the slot (5:
//!   the start minute + 2 · slot), then the kind's fields in the order of
//!   its field list, each with the radix of its values. The field list is
//!   Traquito's JSON (`lowValue`, `highValue`, `stepSize`, or
//!   `valueSegmentList` of `[low, step, high]`); Tracker's and GPS's
//!   (Traquito's drafts) are built in, a flight's own come from a file.
//! - **Zachtek**: the tracked call's own messages, the altitude in the power
//!   field (dBm × 300 m).

use serde::{Deserialize, Serialize};

/// The lanes' centres above the dial (Hz) and how far a tone may be off.
pub const LANES_HZ: [f64; 4] = [1420.0, 1460.0, 1540.0, 1580.0];
pub const LANE_TOL_HZ: f64 = 20.0;
/// WSPR's power levels (dBm), the index is the value encoded.
pub const POWERS: [i32; 19] = [
    0, 3, 7, 10, 13, 17, 20, 23, 27, 30, 33, 37, 40, 43, 47, 50, 53, 57, 60,
];
const START_MINUTES: [u8; 5] = [8, 0, 2, 4, 6];
const ROTATION: [usize; 5] = [4, 2, 0, 3, 1];
const ID1: [char; 3] = ['0', '1', 'Q'];

/// A telemetry scheme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scheme {
    U4b,
    Zachtek,
}

impl Scheme {
    pub fn name(self) -> &'static str {
        match self {
            Scheme::U4b => "U4B",
            Scheme::Zachtek => "Zachtek",
        }
    }

    pub fn parse(s: &str) -> Option<Scheme> {
        match s.trim().to_ascii_lowercase().as_str() {
            "u4b" | "traquito" => Some(Scheme::U4b),
            "zachtek" => Some(Scheme::Zachtek),
            _ => None,
        }
    }
}

/// The band's index in Traquito's list (2190 m, 630 m, 160 m … 10 m, 6 m),
/// from a WSPR dial.
pub fn band_index(dial_hz: f64) -> Option<usize> {
    const EDGES: [(f64, f64); 13] = [
        (0.130e6, 0.140e6),
        (0.470e6, 0.480e6),
        (1.8e6, 2.0e6),
        (3.5e6, 4.0e6),
        (5.25e6, 5.45e6),
        (7.0e6, 7.3e6),
        (10.1e6, 10.15e6),
        (14.0e6, 14.35e6),
        (18.068e6, 18.168e6),
        (21.0e6, 21.45e6),
        (24.89e6, 24.99e6),
        (28.0e6, 29.7e6),
        (50.0e6, 54.0e6),
    ];
    EDGES
        .iter()
        .position(|&(lo, hi)| dial_hz >= lo && dial_hz <= hi)
}

/// The start minutes (0–9 in the 10-minute cycle) of a band, by the
/// channel's minute index 0–4.
pub fn start_minutes(band: usize) -> [u8; 5] {
    let r = ROTATION[band % 5];
    std::array::from_fn(|i| START_MINUTES[(i + 5 - r) % 5])
}

/// The lane of a tone `af_hz` above the dial, if near a lane's centre.
pub fn lane(af_hz: f64) -> Option<u8> {
    LANES_HZ
        .iter()
        .position(|c| (af_hz - c).abs() <= LANE_TOL_HZ)
        .map(|i| i as u8)
}

/// A channel's parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Channel {
    /// 0–599.
    pub id: u16,
    pub id1: char,
    pub id3: u8,
    pub lane: u8,
    /// The minute index 0–4.
    pub minute: u8,
}

impl Channel {
    pub fn from_id(id: u16) -> Option<Channel> {
        if id >= 600 {
            return None;
        }
        Some(Channel {
            id,
            id1: ID1[usize::from(id / 200)],
            id3: ((id % 200) / 20) as u8,
            lane: ((id % 20) / 5) as u8,
            minute: (id % 5) as u8,
        })
    }

    /// The regular message's minute in the 10-minute cycle on `band`; the
    /// basic telemetry is 2 minutes later.
    pub fn start_minute(&self, band: usize) -> u8 {
        start_minutes(band)[usize::from(self.minute)]
    }
}

/// What a basic telemetry message says.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Basic {
    /// The 5th and 6th locator characters (lower case).
    pub sub: String,
    pub alt_m: u32,
    pub temp_c: i32,
    pub volt: f64,
    pub speed_kn: u32,
    pub gps: bool,
}

/// What a telemetry-shaped message is.
#[derive(Debug, Clone, PartialEq)]
pub enum Telemetry {
    Basic {
        id1: char,
        id3: u8,
        basic: Basic,
    },
    /// Type bit 0: Traquito extended, its header and the fields' number.
    Extended {
        id1: char,
        id3: u8,
        kind: u8,
        slot: u8,
        data: u64,
    },
    /// Extended with the reserved field not 0: to be ignored.
    Reserved {
        id1: char,
        id3: u8,
    },
}

/// Extended telemetry's kinds (`HdrType`).
pub const EXT_USER: u8 = 0;
pub const EXT_TRACKER: u8 = 1;
pub const EXT_GPS: u8 = 2;
pub const EXT_VENDOR: u8 = 15;
/// The locator-and-power half's range: 18 · 18 · 10 · 10 · 19.
const GRID_POWER: u64 = 615_600;
/// The most values a field list may have (Traquito's limit).
pub const EXT_CAPACITY: u64 = 608_212_404;

/// The name of an extended kind.
pub fn ext_kind_name(kind: u8) -> String {
    match kind {
        EXT_USER => "user-defined".into(),
        EXT_TRACKER => "Tracker".into(),
        EXT_GPS => "GPS".into(),
        EXT_VENDOR => "vendor".into(),
        k => format!("kind {k}"),
    }
}

fn b36(c: char) -> Option<u32> {
    c.to_digit(36)
}

fn letter(c: char) -> Option<u32> {
    c.is_ascii_uppercase().then(|| c as u32 - 'A' as u32)
}

/// Read a type 1 message's call, grid and power as telemetry; None when
/// it is not shaped so.
pub fn decode(call: &str, grid: &str, dbm: i32) -> Option<Telemetry> {
    let c: Vec<char> = call.trim().chars().collect();
    let g: Vec<char> = grid.trim().chars().collect();
    if c.len() != 6 || g.len() != 4 || !ID1.contains(&c[0]) {
        return None;
    }
    let c2 = b36(c[1].to_ascii_uppercase())?;
    let id3 = c[2].to_digit(10)? as u8;
    let (c4, c5, c6) = (letter(c[3])?, letter(c[4])?, letter(c[5])?);
    let v = ((c2 * 26 + c4) * 26 + c5) * 26 + c6;
    let alt_m = (v % 1068) * 20;
    let g6 = (v / 1068) % 24;
    let g5 = (v / 1068 / 24) % 24;
    let (g1, g2) = (letter(g[0])?, letter(g[1])?);
    let (g3, g4) = (g[2].to_digit(10)?, g[3].to_digit(10)?);
    if g1 > 17 || g2 > 17 {
        return None;
    }
    let p = POWERS.iter().position(|&x| x == dbm)? as u32;
    let w = (((g1 * 18 + g2) * 10 + g3) * 10 + g4) * 19 + p;
    if w.is_multiple_of(2) {
        let n = (u64::from(v) * GRID_POWER + u64::from(w)) / 2;
        if !n.is_multiple_of(4) {
            return Some(Telemetry::Reserved { id1: c[0], id3 });
        }
        let n = n / 4;
        return Some(Telemetry::Extended {
            id1: c[0],
            id3,
            kind: (n % 16) as u8,
            slot: ((n / 16) % 5) as u8,
            data: n / 80,
        });
    }
    let basic = Basic {
        sub: [g5, g6]
            .iter()
            .map(|&x| char::from(b'a' + x as u8))
            .collect(),
        alt_m,
        gps: (w / 2) % 2 == 1,
        speed_kn: ((w / 4) % 42) * 2,
        volt: 3.0 + f64::from(((w / 168) % 40 + 20) % 40) * 0.05,
        temp_c: ((w / 6720) % 90) as i32 - 50,
    };
    Some(Telemetry::Basic {
        id1: c[0],
        id3,
        basic,
    })
}

/// The channel of a basic telemetry message heard on `dial_hz` at tone
/// `af_hz` in the slot starting `utc`.
pub fn channel_of(id1: char, id3: u8, dial_hz: f64, af_hz: f64, utc: i64) -> Option<Channel> {
    channel_of_slot(id1, id3, dial_hz, af_hz, utc, 1)
}

/// The channel of a message in `slot` (0–4: the start minute + 2 · slot;
/// basic telemetry is slot 1).
pub fn channel_of_slot(
    id1: char,
    id3: u8,
    dial_hz: f64,
    af_hz: f64,
    utc: i64,
    slot: u8,
) -> Option<Channel> {
    let band = band_index(dial_hz)?;
    let lane = lane(af_hz)?;
    let minute = (utc.div_euclid(60) % 10) as u8;
    let start = (minute + 10 - (2 * slot) % 10) % 10;
    let minute = start_minutes(band).iter().position(|&m| m == start)? as u8;
    let i1 = ID1.iter().position(|&x| x == id1)? as u16;
    Channel::from_id(i1 * 200 + u16::from(id3) * 20 + u16::from(lane) * 5 + u16::from(minute))
}

/// The call, grid and power that carry `basic` on channel `ch` (the
/// tests', and a flight simulator's; `c2` the free base-36 character the
/// encoder may pick, here from the altitude's high part).
pub fn encode(ch: Channel, b: &Basic) -> Option<(String, String, i32)> {
    let sub: Vec<char> = b.sub.chars().collect();
    if sub.len() != 2 {
        return None;
    }
    let g5 = sub[0] as u32 - 'a' as u32;
    let g6 = sub[1] as u32 - 'a' as u32;
    let v = (g5 * 24 + g6) * 1068 + (b.alt_m / 20).min(1067);
    let c6 = v % 26;
    let c5 = (v / 26) % 26;
    let c4 = (v / 676) % 26;
    let c2 = v / 17_576;
    if c2 >= 36 || g5 >= 24 || g6 >= 24 {
        return None;
    }
    let l = |x: u32| char::from(b'A' + x as u8);
    let call: String = [
        ch.id1,
        char::from_digit(c2, 36)?.to_ascii_uppercase(),
        char::from_digit(u32::from(ch.id3), 10)?,
        l(c4),
        l(c5),
        l(c6),
    ]
    .iter()
    .collect();
    let volt_i = (((b.volt - 3.0) / 0.05).round() as i64).rem_euclid(40) as u32;
    let volt_raw = (volt_i + 20) % 40;
    let temp = u32::try_from(b.temp_c + 50).ok().filter(|t| *t < 90)?;
    let w = 1 + 2 * u32::from(b.gps) + 4 * (b.speed_kn / 2).min(41) + 168 * volt_raw + 6720 * temp;
    let p = w % 19;
    let rest = w / 19;
    let g4 = rest % 10;
    let g3 = (rest / 10) % 10;
    let g2 = (rest / 100) % 18;
    let g1 = rest / 1800;
    if g1 >= 18 {
        return None;
    }
    let grid: String = [
        l(g1),
        l(g2),
        char::from_digit(g3, 10)?,
        char::from_digit(g4, 10)?,
    ]
    .iter()
    .collect();
    Some((call, grid, POWERS[p as usize]))
}

/// One field of an extended message: its values are the segments'
/// `(low, step, high)` in order (a uniform field is one segment); a
/// segment's high is the next one's low, counted once.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub unit: String,
    pub segs: Vec<(f64, f64, f64)>,
}

impl Field {
    /// The values of each segment (the last one's high included).
    fn counts(&self) -> Vec<u64> {
        let last = self.segs.len().saturating_sub(1);
        self.segs
            .iter()
            .enumerate()
            .map(|(i, &(lo, st, hi))| ((hi - lo) / st).round() as u64 + u64::from(i == last))
            .collect()
    }

    /// How many values the field has (its radix in the number).
    pub fn radix(&self) -> u64 {
        self.counts().iter().sum()
    }

    /// The value of index `i`.
    pub fn value(&self, mut i: u64) -> Option<f64> {
        for (&(lo, st, _), n) in self.segs.iter().zip(self.counts()) {
            if i < n {
                return Some(lo + i as f64 * st);
            }
            i -= n;
        }
        None
    }

    /// The index of `x`: clamped, the nearest value, halfway up.
    pub fn index(&self, x: f64) -> u64 {
        let (lo0, hi_last) = (self.segs[0].0, self.segs[self.segs.len() - 1].2);
        let x = x.clamp(lo0, hi_last);
        let mut off = 0;
        let counts = self.counts();
        for (k, (&(lo, st, hi), n)) in self.segs.iter().zip(&counts).enumerate() {
            if x < hi || k == counts.len() - 1 {
                let i = ((x - lo) / st + 0.5 + 1e-9).floor() as u64;
                return off + i.min(n - u64::from(k == counts.len() - 1));
            }
            off += n;
        }
        off
    }
}

/// Read a field list in Traquito's JSON: an array of field objects, or the
/// objects separated by commas as its pages write them.
pub fn parse_fields(text: &str) -> Result<Vec<Field>, String> {
    let t = text.trim();
    let t = if t.starts_with('[') {
        t.to_string()
    } else {
        format!("[{t}]")
    };
    let v: serde_json::Value = serde_json::from_str(&t).map_err(|e| format!("not JSON: {e}"))?;
    let list = v.as_array().ok_or("not a list of fields")?;
    let mut out = Vec::new();
    for f in list {
        let name = f
            .get("name")
            .and_then(|x| x.as_str())
            .ok_or("a field without a name")?
            .to_string();
        let unit = f
            .get("unit")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let num = |k: &str| f.get(k).and_then(serde_json::Value::as_f64);
        let segs = match (
            f.get("valueSegmentList"),
            num("lowValue"),
            num("highValue"),
            num("stepSize"),
        ) {
            (Some(l), _, _, _) => l
                .as_array()
                .ok_or_else(|| format!("{name}: valueSegmentList is not a list"))?
                .iter()
                .map(|s| {
                    match s.as_array().map(|a| {
                        a.iter()
                            .filter_map(serde_json::Value::as_f64)
                            .collect::<Vec<_>>()
                    }) {
                        Some(a) if a.len() == 3 => Ok((a[0], a[1], a[2])),
                        _ => Err(format!("{name}: a segment is [low, step, high]")),
                    }
                })
                .collect::<Result<Vec<_>, _>>()?,
            (None, Some(lo), Some(hi), Some(st)) => vec![(lo, st, hi)],
            _ => {
                return Err(format!(
                    "{name}: lowValue, highValue and stepSize, or valueSegmentList"
                ));
            }
        };
        if segs.is_empty() {
            return Err(format!("{name}: no values"));
        }
        for (k, &(lo, st, hi)) in segs.iter().enumerate() {
            let n = (hi - lo) / st;
            if !(lo.is_finite() && hi.is_finite() && st > 0.0 && lo < hi)
                || (n - n.round()).abs() > 1e-6
            {
                return Err(format!("{name}: {lo} to {hi} is not whole steps of {st}"));
            }
            if k > 0 && (segs[k - 1].2 - lo).abs() > 1e-9 {
                return Err(format!(
                    "{name}: a segment must start where the one before ends"
                ));
            }
        }
        out.push(Field { name, unit, segs });
    }
    let total = out.iter().try_fold(1u64, |a, f| {
        a.checked_mul(f.radix()).filter(|&x| x <= EXT_CAPACITY)
    });
    if total.is_none() {
        return Err(format!("more values than a message holds ({EXT_CAPACITY})"));
    }
    Ok(out)
}

/// Traquito's Tracker draft (kind 1).
pub fn tracker_fields() -> Vec<Field> {
    parse_fields(
        r#"{"name":"Id13","unit":"Idx","lowValue":0,"highValue":19,"stepSize":1},
        {"name":"Temp","unit":"F","valueSegmentList":[[-80,5,40],[40,8,64]]},
        {"name":"Voltage","unit":"V","valueSegmentList":[[2.7,0.08,3.1],[3.1,0.06,5.26],[5.26,0.08,6.06]]},
        {"name":"Window","unit":"SeqNo","lowValue":1,"highValue":6,"stepSize":1},
        {"name":"GpsLockType","unit":"Enum","lowValue":0,"highValue":2,"stepSize":1},
        {"name":"SubLat","unit":"Idx","lowValue":0,"highValue":33,"stepSize":1},
        {"name":"SubLng","unit":"Idx","lowValue":0,"highValue":33,"stepSize":1}"#,
    )
    .expect("the Tracker fields")
}

/// Traquito's GPS draft (kind 2).
pub fn gps_fields() -> Vec<Field> {
    parse_fields(
        r#"{"name":"Latitude","unit":"Idx","lowValue":0,"highValue":126,"stepSize":1},
        {"name":"Longitude","unit":"Idx","lowValue":0,"highValue":253,"stepSize":1},
        {"name":"Altitude","unit":"Ft","valueSegmentList":[[0,75,6000],[6000,200,10000],[10000,250,27000],[27000,200,30000],[30000,150,36000],[36000,75,45000],[45000,150,54000],[54000,500,65000]]},
        {"name":"Speed","unit":"MPH","valueSegmentList":[[0,5,100],[100,7,170],[170,10,250],[250,12,310]]}"#,
    )
    .expect("the GPS fields")
}

/// GPS's cells: 127 rows of latitude, 254 columns of longitude, 34 × 34
/// sub-cells in the Tracker message.
pub const GPS_ROWS: f64 = 127.0;
pub const GPS_COLS: f64 = 254.0;
pub const GPS_SUB: f64 = 34.0;

/// A GPS cell's (row, column) and the Tracker's sub-cell to a position:
/// the middle of the sub-cell, else of the cell.
pub fn gps_position(row: f64, col: f64, sub: Option<(f64, f64)>) -> (f64, f64) {
    let (h, w) = (180.0 / GPS_ROWS, 360.0 / GPS_COLS);
    let (fr, fc) = match sub {
        Some((sl, sg)) => ((sl + 0.5) / GPS_SUB, (sg + 0.5) / GPS_SUB),
        None => (0.5, 0.5),
    };
    (-90.0 + (row + fr) * h, -180.0 + (col + fc) * w)
}

/// The fields' values from an extended message's number; None when it
/// does not fit the list (more digits than the fields take).
pub fn read_fields(fields: &[Field], mut data: u64) -> Option<Vec<f64>> {
    let mut out = Vec::with_capacity(fields.len());
    for f in fields {
        let r = f.radix();
        out.push(f.value(data % r)?);
        data /= r;
    }
    (data == 0).then_some(out)
}

/// The number of values (the inverse of `read_fields`).
pub fn pack_fields(fields: &[Field], values: &[f64]) -> u64 {
    fields
        .iter()
        .zip(values)
        .rev()
        .fold(0, |n, (f, &x)| n * f.radix() + f.index(x))
}

/// The call, grid and power that carry an extended message on channel `ch`.
pub fn encode_extended(
    ch: Channel,
    kind: u8,
    slot: u8,
    data: u64,
) -> Option<(String, String, i32)> {
    let n = ((data * 5 + u64::from(slot)) * 16 + u64::from(kind)) * 8;
    let (v, w) = (n / GRID_POWER, n % GRID_POWER);
    let (c6, c5, c4, c2) = (v % 26, (v / 26) % 26, (v / 676) % 26, v / 17_576);
    if c2 >= 36 || kind >= 16 || slot >= 5 {
        return None;
    }
    let l = |x: u64| char::from(b'A' + x as u8);
    let call: String = [
        ch.id1,
        char::from_digit(c2 as u32, 36)?.to_ascii_uppercase(),
        char::from_digit(u32::from(ch.id3), 10)?,
        l(c4),
        l(c5),
        l(c6),
    ]
    .iter()
    .collect();
    let (p, rest) = (w % 19, w / 19);
    let grid: String = [
        l(rest / 1800),
        l((rest / 100) % 18),
        char::from_digit((rest / 10 % 10) as u32, 10)?,
        char::from_digit((rest % 10) as u32, 10)?,
    ]
    .iter()
    .collect();
    Some((call, grid, POWERS[p as usize]))
}

/// An extended field as read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ExtField {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unit: String,
    pub value: f64,
}

/// What an extended message said: its kind and slot, and its fields when
/// their list is known, else the raw number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ext {
    pub kind: u8,
    pub slot: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<ExtField>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<u64>,
}

impl Ext {
    /// `Temp 59 F, Voltage 3.9 V` (or the raw number).
    pub fn text(&self) -> String {
        if self.fields.is_empty() {
            return format!(
                "{} slot {}: {} (no field list)",
                ext_kind_name(self.kind),
                self.slot,
                self.raw.unwrap_or(0)
            );
        }
        let v: Vec<String> = self
            .fields
            .iter()
            .map(|f| {
                let x = format!("{}", (f.value * 1000.0).round() / 1000.0);
                if f.unit.is_empty() {
                    format!("{} {x}", f.name)
                } else {
                    format!("{} {x} {}", f.name, f.unit)
                }
            })
            .collect();
        format!(
            "{} slot {}: {}",
            ext_kind_name(self.kind),
            self.slot,
            v.join(", ")
        )
    }
}

/// A balloon's position and readings from one slot (or a pair), as the
/// day file's `tele` object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Fix {
    pub scheme: Scheme,
    /// U4B: the channel.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel: Option<u16>,
    /// The flight's call (empty: no regular message to pair with).
    #[serde(default)]
    pub call: String,
    /// The locator: 6 characters with a regular message, else the 5th and
    /// 6th alone (U4B) or the message's own (Zachtek).
    pub grid: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    pub alt_m: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_c: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volt: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_kn: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gps: Option<bool>,
    /// The call is from the tracked list (else guessed from the one regular
    /// message in the lane, or none).
    #[serde(default)]
    pub tracked: bool,
    /// Traquito extended: what the message said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ext: Option<Ext>,
}

impl Fix {
    /// Whether the altitude is known: an extended message without a
    /// position (Tracker without its GPS cell, user-defined) has none.
    pub fn has_alt(&self) -> bool {
        self.ext.is_none() || self.lat.is_some()
    }

    /// The row key of the balloon: its call, else `?` and the channel.
    pub fn key(&self) -> String {
        if !self.call.is_empty() {
            self.call.clone()
        } else if let Some(c) = self.channel {
            format!("?{c}")
        } else {
            "?".into()
        }
    }
}

/// Zachtek's altitude (m) from its power field.
pub fn zachtek_alt_m(dbm: i32) -> u32 {
    u32::try_from(dbm).unwrap_or(0) * 300
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_name_their_parts() {
        let c = Channel::from_id(0).unwrap();
        assert_eq!((c.id1, c.id3, c.lane, c.minute), ('0', 0, 0, 0));
        let c = Channel::from_id(599).unwrap();
        assert_eq!((c.id1, c.id3, c.lane, c.minute), ('Q', 9, 3, 4));
        let c = Channel::from_id(347).unwrap();
        assert_eq!((c.id1, c.id3, c.lane, c.minute), ('1', 7, 1, 2));
        assert!(Channel::from_id(600).is_none());
    }

    #[test]
    fn start_minutes_rotate_by_band() {
        assert_eq!(band_index(14_095_600.0), Some(7));
        assert_eq!(band_index(28_124_600.0), Some(11));
        assert_eq!(band_index(136_000.0), Some(0));
        assert_eq!(band_index(9_000_000.0), None);
        assert_eq!(start_minutes(7), [8, 0, 2, 4, 6], "20 m");
        assert_eq!(start_minutes(11), [4, 6, 8, 0, 2], "10 m");
    }

    #[test]
    fn lanes_are_40_hz_bands_without_the_middle() {
        assert_eq!(lane(1420.0), Some(0));
        assert_eq!(lane(1477.0), Some(1));
        assert_eq!(lane(1500.0), None, "the middle is unused");
        assert_eq!(lane(1561.0), Some(3));
        assert_eq!(lane(1300.0), None);
    }

    #[test]
    fn a_hand_worked_message_decodes() {
        // call 0A1BCD: v = ((10·26 + 1)·26 + 2)·26 + 3 = 176 491;
        // alt (176 491 % 1068)·20 = 271·20 = 5420 m; v / 1068 = 165:
        // grid6 165 % 24 = 21 'v', grid5 165 / 24 % 24 = 6 'g'
        // grid AA00 power 10 (index 3): w = 3: basic, GPS on, speed 0,
        // volt (0 + 20) % 40 = 20 → 4.00 V, temp 0 − 50 = −50 °C
        let t = decode("0A1BCD", "AA00", 10).unwrap();
        let Telemetry::Basic { id1, id3, basic } = t else {
            panic!("{t:?}")
        };
        assert_eq!((id1, id3), ('0', 1));
        assert_eq!(basic.sub, "gv");
        assert_eq!(basic.alt_m, 5420);
        assert!(basic.gps);
        assert_eq!(basic.speed_kn, 0);
        assert!((basic.volt - 4.0).abs() < 1e-9);
        assert_eq!(basic.temp_c, -50);
        // power 7 (index 2): w even, extended
        assert!(matches!(
            decode("0A1BCD", "AA00", 7),
            Some(
                Telemetry::Extended {
                    id1: '0',
                    id3: 1,
                    ..
                } | Telemetry::Reserved { id1: '0', id3: 1 }
            )
        ));
    }

    #[test]
    fn other_messages_are_not_telemetry() {
        assert!(decode("LY2BOS", "KO24", 37).is_none(), "a call");
        assert!(decode("0A1BC", "AA00", 10).is_none(), "five characters");
        assert!(decode("2A1BCD", "AA00", 10).is_none(), "id1 not 0, 1, Q");
        assert!(decode("0AXBCD", "AA00", 10).is_none(), "third not a digit");
        assert!(decode("0A1BCD", "AA00", 11).is_none(), "not a WSPR power");
        assert!(decode("0A1BCD", "SA00", 10).is_none(), "not a field letter");
    }

    #[test]
    fn encoding_and_decoding_round_trip() {
        let ch = Channel::from_id(347).unwrap();
        for (sub, alt, temp, volt, speed, gps) in [
            ("ab", 12_340, -42, 3.35, 18, true),
            ("xx", 0, 39, 4.95, 82, false),
            ("mm", 21_340, 0, 3.0, 0, true),
        ] {
            let b = Basic {
                sub: sub.into(),
                alt_m: alt,
                temp_c: temp,
                volt,
                speed_kn: speed,
                gps,
            };
            let (call, grid, dbm) = encode(ch, &b).unwrap();
            let Some(Telemetry::Basic { id1, id3, basic }) = decode(&call, &grid, dbm) else {
                panic!("{call} {grid} {dbm}")
            };
            assert_eq!((id1, id3), (ch.id1, ch.id3));
            assert_eq!(basic.sub, b.sub);
            assert_eq!(basic.alt_m, b.alt_m);
            assert_eq!(
                (basic.temp_c, basic.speed_kn, basic.gps),
                (temp, speed, gps)
            );
            assert!((basic.volt - volt).abs() < 1e-9, "{} {volt}", basic.volt);
        }
    }

    #[test]
    fn the_channel_comes_from_band_lane_and_minute() {
        // channel 347 on 20 m: lane 1 (1460 Hz), minute index 2: regular
        // at minute 2, telemetry at minute 4
        let ch = Channel::from_id(347).unwrap();
        assert_eq!(ch.start_minute(7), 2);
        let utc = 1_800_000_000 + 4 * 60; // 1 800 000 000 is minute 0 of a cycle
        assert_eq!((1_800_000_000i64 / 60) % 10, 0);
        assert_eq!(channel_of('1', 7, 14_095_600.0, 1462.0, utc), Some(ch));
        assert_eq!(
            channel_of('1', 7, 14_095_600.0, 1500.0, utc),
            None,
            "no lane"
        );
        assert_eq!(
            channel_of('1', 7, 14_095_600.0, 1462.0, utc + 60),
            None,
            "an odd minute"
        );
    }

    /// Traquito's pages' worked examples (channel 123 on 20 m: id "06",
    /// slot 2).
    #[test]
    fn traquitos_extended_examples_decode_and_encode() {
        let user = parse_fields(
            r#"{"name":"SatCountUSA","unit":"Count","lowValue":0,"highValue":128,"stepSize":4},
            {"name":"SatCountChina","unit":"Count","lowValue":0,"highValue":128,"stepSize":4},
            {"name":"SatCountRussia","unit":"Count","lowValue":0,"highValue":128,"stepSize":4},
            {"name":"LockTimeSecs","unit":"Secs","lowValue":0,"highValue":30,"stepSize":0.5},
            {"name":"LockTimeSecsAvg","unit":"Secs","lowValue":0,"highValue":30,"stepSize":0.5}"#,
        )
        .unwrap();
        let Some(Telemetry::Extended {
            id1,
            id3,
            kind,
            slot,
            data,
        }) = decode("036KVF", "PP73", 30)
        else {
            panic!()
        };
        assert_eq!((id1, id3, kind, slot), ('0', 6, EXT_USER, 2));
        assert_eq!(
            read_fields(&user, data).unwrap(),
            [12.0, 12.0, 0.0, 10.5, 13.0]
        );
        let ch = Channel::from_id(123).unwrap();
        let n = pack_fields(&user, &[12.0, 10.0, 0.0, 10.74, 12.76]);
        assert_eq!(n, data, "10 rounds to 12, 10.74 to 10.5, 12.76 to 13");
        assert_eq!(
            encode_extended(ch, EXT_USER, 2, n),
            Some(("036KVF".into(), "PP73".into(), 30))
        );

        let vendor = parse_fields(
            r#"[{"name":"UptimeMinutes","lowValue":0,"highValue":3600,"stepSize":1},
            {"name":"RebootsTodayCount","lowValue":0,"highValue":100,"stepSize":1}]"#,
        )
        .unwrap();
        let Some(Telemetry::Extended {
            kind, slot, data, ..
        }) = decode("006AAH", "KK13", 30)
        else {
            panic!()
        };
        assert_eq!((kind, slot), (EXT_VENDOR, 2));
        assert_eq!(read_fields(&vendor, data).unwrap(), [95.0, 2.0]);
        assert!(
            read_fields(&vendor[..1], data).is_none(),
            "a list too short does not fit"
        );
    }

    #[test]
    fn segmented_fields_count_shared_bounds_once_and_round_halfway_up() {
        let f = &parse_fields(r#"{"name":"ClockDrift","unit":"ms","valueSegmentList":[[-25,5,-5],[-5,1,5],[5,5,25]]}"#).unwrap()[0];
        assert_eq!(f.radix(), 19);
        assert_eq!(
            (
                f.value(0),
                f.value(4),
                f.value(14),
                f.value(18),
                f.value(19)
            ),
            (Some(-25.0), Some(-5.0), Some(5.0), Some(25.0), None)
        );
        assert_eq!(
            (
                f.index(-5.0),
                f.index(5.0),
                f.index(25.0),
                f.index(99.0),
                f.index(-99.0)
            ),
            (4, 14, 18, 18, 0)
        );
        assert_eq!(f.index(7.5), 15, "halfway up: 10");
        let g = gps_fields();
        assert_eq!(
            g.iter().map(Field::radix).collect::<Vec<_>>(),
            [127, 254, 426, 44]
        );
        let t = tracker_fields();
        assert_eq!(t.iter().map(Field::radix).product::<u64>(), 605_928_960);
        // GPS's page: 40.742, -70.032 is row 92, column 77
        let (la, lo) = gps_position(92.0, 77.0, None);
        assert!(
            (la - 41.102).abs() < 0.001 && (lo - -70.157).abs() < 0.001,
            "{la} {lo}"
        );
        let (la, _) = gps_position(92.0, 77.0, Some((0.0, 0.0)));
        assert!(la < 41.102 - 0.6, "the sub-cell's corner");
        // what a list cannot be
        assert!(parse_fields(r#"{"name":"A","lowValue":0,"highValue":10,"stepSize":3}"#).is_err());
        assert!(parse_fields(r#"{"name":"A","valueSegmentList":[[0,1,5],[6,1,9]]}"#).is_err());
        assert!(
            parse_fields(r#"{"name":"A","lowValue":0,"highValue":1000000000,"stepSize":1}"#)
                .is_err()
        );
        assert!(parse_fields(r#"{"lowValue":0}"#).is_err());
    }

    #[test]
    fn an_extended_message_in_any_slot_names_its_channel() {
        let ch = Channel::from_id(347).unwrap();
        // 20 m, start minute 2: slot 3 is minute 8
        let utc = 1_800_000_000 + 8 * 60;
        assert_eq!(
            channel_of_slot('1', 7, 14_095_600.0, 1462.0, utc, 3),
            Some(ch)
        );
        assert_eq!(
            channel_of_slot('1', 7, 14_095_600.0, 1462.0, utc, 2).map(|c| c.id),
            Some(348),
            "the same minute in slot 2 is the next channel's"
        );
        let (c, g, p) = encode_extended(ch, EXT_GPS, 3, 12_345).unwrap();
        assert_eq!(
            decode(&c, &g, p),
            Some(Telemetry::Extended {
                id1: '1',
                id3: 7,
                kind: EXT_GPS,
                slot: 3,
                data: 12_345
            })
        );
    }

    #[test]
    fn schemes_parse_and_zachtek_reads_its_power() {
        assert_eq!(Scheme::parse("traquito"), Some(Scheme::U4b));
        assert_eq!(Scheme::parse("ZACHTEK"), Some(Scheme::Zachtek));
        assert_eq!(Scheme::parse("x"), None);
        assert_eq!(zachtek_alt_m(37), 11_100);
    }
}
