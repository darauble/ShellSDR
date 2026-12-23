//! RDS groups to what the station says (IEC 62106): PI, PS, PTY, PTYN,
//! TP / TA, RadioText, RadioText Plus (artist and title), the clock (CT),
//! the alternative frequencies (AF) and the country code (ECC).
//!
//! A text is taken only when complete and received the same twice in a
//! row (SPECIFICATION 65.1): half-received or garbled text never comes out.
//! The decoder keeps the current values ([`RdsInfo`]) and the changes since
//! the last call ([`RdsEvent`], each with its time).

use serde::{Deserialize, Serialize};

use super::blocks::Group;
use super::charset::text_of;

/// The RadioText Plus application id (ODA AID).
const RT_PLUS_AID: u16 = 0x4BD7;
/// Seconds without a new alternative frequency before the list is told.
const AF_SETTLE_S: f64 = 10.0;
/// PTY 31: Alarm (RDS) / Emergency (RBDS).
pub const PTY_ALARM: u8 = 31;

/// The European (RDS) programme type names.
pub const PTY_NAMES: [&str; 32] = [
    "None",
    "News",
    "Current Affairs",
    "Information",
    "Sport",
    "Education",
    "Drama",
    "Culture",
    "Science",
    "Varied",
    "Pop Music",
    "Rock Music",
    "Easy Listening",
    "Light Classical",
    "Serious Classical",
    "Other Music",
    "Weather",
    "Finance",
    "Children's",
    "Social Affairs",
    "Religion",
    "Phone-in",
    "Travel",
    "Leisure",
    "Jazz Music",
    "Country Music",
    "National Music",
    "Oldies Music",
    "Folk Music",
    "Documentary",
    "Alarm Test",
    "Alarm",
];

/// The name of programme type `pty`.
pub fn pty_name(pty: u8) -> &'static str {
    PTY_NAMES.get(usize::from(pty)).copied().unwrap_or("?")
}

/// What the station says now.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RdsInfo {
    pub pi: Option<u16>,
    pub ps: String,
    pub pty: u8,
    pub ptyn: String,
    pub tp: bool,
    pub ta: bool,
    pub rt: String,
    /// The song (RadioText Plus): artist, title.
    pub song: Option<(String, String)>,
    /// Alternative frequencies (kHz, ascending).
    pub af: Vec<u32>,
    pub ecc: Option<u8>,
    /// The station's clock: UTC seconds and its local offset (minutes),
    /// and the receiver's time it came at.
    pub ct: Option<(i64, i32, f64)>,
    /// Blocks are being read.
    pub synced: bool,
    /// Good (or mended) blocks of all, over the last few seconds (0..1).
    pub quality: f32,
}

/// A change, as the log writes it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum RdsEvent {
    /// A new PI (a station, or another one on the same frequency).
    Pi(u16),
    Ps(String),
    Rt(String),
    Pty(u8),
    Ptyn(String),
    Tp(bool),
    Ta(bool),
    Song {
        artist: String,
        title: String,
    },
    /// The station's clock: UTC seconds, its local offset (minutes).
    Ct {
        utc: i64,
        offset_min: i32,
    },
    Af(Vec<u32>),
    Ecc(u8),
}

/// A text being assembled from segments.
#[derive(Debug, Clone, Default)]
struct Segments {
    chars: Vec<u8>,
    have: u32,
    /// The last complete text, waiting to be seen again.
    candidate: Option<String>,
}

impl Segments {
    fn new(len: usize) -> Self {
        Self {
            chars: vec![b' '; len],
            ..Self::default()
        }
    }

    fn clear(&mut self) {
        self.chars.iter_mut().for_each(|c| *c = b' ');
        self.have = 0;
        self.candidate = None;
    }

    fn put(&mut self, at: usize, bytes: &[u8], seg: usize) {
        for (i, b) in bytes.iter().enumerate() {
            if let Some(c) = self.chars.get_mut(at + i) {
                *c = *b;
            }
        }
        self.have |= 1 << seg;
    }

    /// The text when segments `0..n` are all in: confirmed when it came the
    /// same twice in a row.
    fn complete(&mut self, n: usize) -> Option<String> {
        let mask = if n >= 32 { u32::MAX } else { (1 << n) - 1 };
        if self.have & mask != mask {
            return None;
        }
        self.have = 0;
        let t = text_of(&self.chars).trim_end().to_string();
        if self.candidate.as_deref() == Some(t.as_str()) {
            Some(t)
        } else {
            self.candidate = Some(t);
            None
        }
    }
}

/// RadioText Plus tags of the current RadioText.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct RtPlusTags {
    /// (content type, start, length) of the two tags.
    tags: [(u8, usize, usize); 2],
    toggle: bool,
    running: bool,
}

/// The decoder of one station's groups.
#[derive(Debug, Clone)]
pub struct RdsDecoder {
    info: RdsInfo,
    events: Vec<(f64, RdsEvent)>,
    /// A PI seen once, waiting for the next group to agree.
    pi_candidate: Option<u16>,
    ps: Segments,
    rt: Segments,
    rt_ab: Option<bool>,
    ptyn: Segments,
    pty_candidate: Option<u8>,
    ta_candidate: Option<bool>,
    af: std::collections::BTreeSet<u32>,
    af_reported: usize,
    /// When the AF list last grew (it is told once it settles).
    af_grew: f64,
    rt_plus_group: Option<u8>,
    rt_plus: Option<RtPlusTags>,
}

impl Default for RdsDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl RdsDecoder {
    pub fn new() -> Self {
        Self {
            info: RdsInfo::default(),
            events: Vec::new(),
            pi_candidate: None,
            ps: Segments::new(8),
            rt: Segments::new(64),
            rt_ab: None,
            ptyn: Segments::new(8),
            pty_candidate: None,
            ta_candidate: None,
            af: Default::default(),
            af_reported: 0,
            af_grew: 0.0,
            rt_plus_group: None,
            rt_plus: None,
        }
    }

    /// What the station says now.
    pub fn info(&self) -> &RdsInfo {
        &self.info
    }

    /// Set the sync state and quality (from the block reader).
    pub fn set_reception(&mut self, synced: bool, quality: f32) {
        self.info.synced = synced;
        self.info.quality = quality;
    }

    /// The changes since the last call.
    pub fn take_events(&mut self) -> Vec<(f64, RdsEvent)> {
        std::mem::take(&mut self.events)
    }

    fn event(&mut self, t: f64, e: RdsEvent) {
        self.events.push((t, e));
    }

    /// Forget the station (a new PI): its texts and lists.
    fn reset_station(&mut self) {
        let keep = (self.info.synced, self.info.quality);
        self.info = RdsInfo {
            synced: keep.0,
            quality: keep.1,
            ..RdsInfo::default()
        };
        self.ps.clear();
        self.rt.clear();
        self.ptyn.clear();
        self.rt_ab = None;
        self.pty_candidate = None;
        self.ta_candidate = None;
        self.af.clear();
        self.af_reported = 0;
        self.rt_plus_group = None;
        self.rt_plus = None;
    }

    /// One group, received at `t` (UTC seconds).
    pub fn group(&mut self, g: &Group, t: f64) {
        let [a, b, c, d] = g.blocks;
        if let Some(pi) = a.or(if g.c_prime { c } else { None }) {
            if self.pi_candidate == Some(pi) && self.info.pi != Some(pi) {
                self.reset_station();
                self.info.pi = Some(pi);
                self.event(t, RdsEvent::Pi(pi));
            }
            self.pi_candidate = Some(pi);
        }
        // the rest belongs to the confirmed station only
        if self.info.pi.is_none() || a.is_some_and(|pi| Some(pi) != self.info.pi) {
            return;
        }
        let Some(b) = b else {
            return;
        };
        let gtype = (b >> 12) as u8;
        let version_b = b & 0x0800 != 0;
        let tp = b & 0x0400 != 0;
        let pty = ((b >> 5) & 0x1F) as u8;
        if tp != self.info.tp {
            self.info.tp = tp;
            self.event(t, RdsEvent::Tp(tp));
        }
        if pty != self.info.pty {
            if self.pty_candidate == Some(pty) {
                self.info.pty = pty;
                self.event(t, RdsEvent::Pty(pty));
            }
            self.pty_candidate = Some(pty);
        } else {
            self.pty_candidate = None;
        }
        let code = (gtype << 1) | u8::from(version_b);
        match (gtype, version_b) {
            (0, _) => self.group0(b, c, d, version_b, t),
            (1, false) => {
                if let Some(c) = c
                    && (c >> 12) & 0x7 == 0
                {
                    let ecc = (c & 0xFF) as u8;
                    if self.info.ecc != Some(ecc) {
                        self.info.ecc = Some(ecc);
                        self.event(t, RdsEvent::Ecc(ecc));
                    }
                }
            }
            (2, _) => self.group2(b, c, d, version_b, t),
            (3, false) => {
                if let Some(d) = d
                    && d == RT_PLUS_AID
                {
                    self.rt_plus_group = Some((b & 0x1F) as u8);
                }
            }
            (4, false) => self.group4(b, c, d, t),
            (10, false) => {
                let seg = usize::from(b & 1);
                if let (Some(c), Some(d)) = (c, d) {
                    let bytes = [(c >> 8) as u8, c as u8, (d >> 8) as u8, d as u8];
                    self.ptyn.put(seg * 4, &bytes, seg);
                    if let Some(n) = self.ptyn.complete(2)
                        && n != self.info.ptyn
                    {
                        self.info.ptyn = n.clone();
                        self.event(t, RdsEvent::Ptyn(n));
                    }
                }
            }
            _ => {}
        }
        if Some(code) == self.rt_plus_group {
            self.rt_plus_tags(b, c, d, t);
        }
    }

    fn group0(&mut self, b: u16, c: Option<u16>, d: Option<u16>, version_b: bool, t: f64) {
        let ta = b & 0x10 != 0;
        if ta != self.info.ta {
            if self.ta_candidate == Some(ta) {
                self.info.ta = ta;
                self.event(t, RdsEvent::Ta(ta));
            }
            self.ta_candidate = Some(ta);
        } else {
            self.ta_candidate = None;
        }
        let seg = usize::from(b & 0x3);
        if let Some(d) = d {
            self.ps.put(seg * 2, &[(d >> 8) as u8, d as u8], seg);
            if let Some(ps) = self.ps.complete(4)
                && ps != self.info.ps
            {
                self.info.ps = ps.clone();
                self.event(t, RdsEvent::Ps(ps));
            }
        }
        if !version_b && let Some(c) = c {
            let (a, b) = ((c >> 8) as u8, c as u8);
            // 250: the code after it is an LF/MF frequency, not FM
            for code in [a, if a == 250 { 0 } else { b }] {
                if (1..=204).contains(&code) {
                    self.af.insert(87_500 + 100 * u32::from(code));
                }
            }
            if self.af.len() != self.info.af.len() {
                self.info.af = self.af.iter().copied().collect();
                self.af_grew = t;
            }
        }
        // the list is told when it has not grown for a while
        if self.info.af.len() != self.af_reported && t - self.af_grew >= AF_SETTLE_S {
            self.af_reported = self.info.af.len();
            self.event(t, RdsEvent::Af(self.info.af.clone()));
        }
    }

    fn group2(&mut self, b: u16, c: Option<u16>, d: Option<u16>, version_b: bool, t: f64) {
        let ab = b & 0x10 != 0;
        if self.rt_ab.is_some_and(|x| x != ab) {
            // a new text: start over
            self.rt.clear();
        }
        self.rt_ab = Some(ab);
        let seg = usize::from(b & 0xF);
        let (bytes, width): (Vec<u8>, usize) = if version_b {
            let Some(d) = d else { return };
            (vec![(d >> 8) as u8, d as u8], 2)
        } else {
            let (Some(c), Some(d)) = (c, d) else { return };
            (vec![(c >> 8) as u8, c as u8, (d >> 8) as u8, d as u8], 4)
        };
        self.rt.put(seg * width, &bytes, seg);
        // the text ends at a carriage return, or fills every segment
        let end = self
            .rt
            .chars
            .iter()
            .take(16 * width)
            .position(|c| *c == 0x0D)
            .map(|p| p / width + 1)
            .unwrap_or(16);
        if self.rt.have & ((1 << end) - 1) == (1 << end) - 1 {
            let limit = self
                .rt
                .chars
                .iter()
                .take(16 * width)
                .position(|c| *c == 0x0D)
                .unwrap_or(16 * width);
            let saved = self.rt.chars.clone();
            self.rt.chars.truncate(limit);
            let got = self.rt.complete(end);
            self.rt.chars = saved;
            if let Some(rt) = got
                && rt != self.info.rt
            {
                self.info.rt = rt.clone();
                self.event(t, RdsEvent::Rt(rt));
                self.song_from_tags(t);
            }
        }
    }

    fn group4(&mut self, b: u16, c: Option<u16>, d: Option<u16>, t: f64) {
        let (Some(c), Some(d)) = (c, d) else { return };
        let mjd = (u32::from(b & 0x3) << 15) | u32::from(c >> 1);
        let hour = (u32::from(c & 1) << 4) | u32::from(d >> 12);
        let minute = u32::from((d >> 6) & 0x3F);
        let offset = i32::from(d & 0x1F) * 30 * if d & 0x20 != 0 { -1 } else { 1 };
        if mjd < 40_587 || hour > 23 || minute > 59 {
            return;
        }
        let utc = (i64::from(mjd) - 40_587) * 86_400 + i64::from(hour * 3600 + minute * 60);
        self.info.ct = Some((utc, offset, t));
        self.event(
            t,
            RdsEvent::Ct {
                utc,
                offset_min: offset,
            },
        );
    }

    fn rt_plus_tags(&mut self, b: u16, c: Option<u16>, d: Option<u16>, t: f64) {
        let (Some(c), Some(d)) = (c, d) else { return };
        let toggle = b & 0x10 != 0;
        let running = b & 0x08 != 0;
        let t1 = (((b & 0x7) << 3) | (c >> 13)) as u8;
        let s1 = usize::from((c >> 7) & 0x3F);
        let l1 = usize::from((c >> 1) & 0x3F) + 1;
        let t2 = (((c & 1) << 5) | (d >> 11)) as u8;
        let s2 = usize::from((d >> 5) & 0x3F);
        let l2 = usize::from(d & 0x1F) + 1;
        let tags = RtPlusTags {
            tags: [(t1, s1, l1), (t2, s2, l2)],
            toggle,
            running,
        };
        if self.rt_plus != Some(tags) {
            self.rt_plus = Some(tags);
            self.song_from_tags(t);
        }
    }

    /// The song, when the tags name an artist and a title in the current
    /// RadioText.
    fn song_from_tags(&mut self, t: f64) {
        let Some(tags) = self.rt_plus else { return };
        if !tags.running || self.info.rt.is_empty() {
            return;
        }
        let chars: Vec<char> = self.info.rt.chars().collect();
        let part = |(ty, s, l): (u8, usize, usize), want: u8| -> Option<String> {
            (ty == want && s + l <= chars.len())
                .then(|| {
                    chars[s..s + l]
                        .iter()
                        .collect::<String>()
                        .trim()
                        .to_string()
                })
                .filter(|x| !x.is_empty())
        };
        // content types: 1 ITEM.TITLE, 4 ITEM.ARTIST
        let find = |want| tags.tags.iter().find_map(|tg| part(*tg, want));
        let (Some(artist), Some(title)) = (find(4), find(1)) else {
            return;
        };
        let song = Some((artist.clone(), title.clone()));
        if self.info.song != song {
            self.info.song = song;
            self.event(t, RdsEvent::Song { artist, title });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::encoder::{TxGroup, ps_groups, rt_groups, rt_plus_groups};
    use super::*;

    fn feed(d: &mut RdsDecoder, gs: &[TxGroup]) {
        for g in gs {
            d.group(
                &Group {
                    blocks: g.blocks.map(Some),
                    c_prime: g.c_prime,
                },
                0.0,
            );
        }
    }

    #[test]
    fn an_lf_mf_frequency_is_not_taken_for_fm() {
        let mut d = RdsDecoder::new();
        // 250 then code 5 (an LF/MF frequency); then a real pair
        feed(&mut d, &ps_groups(0x5201, 10, "LRT", (250, 5)));
        feed(&mut d, &ps_groups(0x5201, 10, "LRT", (75, 100)));
        assert_eq!(d.af.iter().copied().collect::<Vec<_>>(), [95_000, 97_500]);
    }

    #[test]
    fn radiotext_comes_when_complete_twice_and_tags_name_the_song() {
        let mut d = RdsDecoder::new();
        feed(&mut d, &ps_groups(0x5201, 10, "LRT", (0, 0)));
        let rt = rt_groups(0x5201, 10, "Now: Foje - Laikas", false);
        feed(&mut d, &rt);
        assert_eq!(d.info().rt, "", "once is not enough");
        feed(&mut d, &rt);
        assert_eq!(d.info().rt, "Now: Foje - Laikas");
        feed(&mut d, &rt_plus_groups(0x5201, 10, (12, 6), (5, 4)));
        assert_eq!(d.info().song, Some(("Foje".into(), "Laikas".into())));
    }
}
