//! The dials (spec 71.4, 71.12): where each mode is heard, built in from
//! WSJT-X's list, plus the user's own; and which of them a VFO decodes.

use mfsk_core::prelude::Mode;
use serde::{Deserialize, Serialize};

/// A mode of the type. The later modes (71.20) are one T/R period each:
/// FST4 60 s and FST4W 120 s (the common ones), Q65 30 s A (terrestrial)
/// and 60 s A (EME).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Sub {
    Ft8,
    Ft4,
    Wspr,
    Fst4,
    Fst4w,
    Jt9,
    Jt65,
    Q65a30,
    Q65a60,
    Msk144,
}

impl Sub {
    pub const ALL: [Sub; 10] = [
        Sub::Ft8,
        Sub::Ft4,
        Sub::Wspr,
        Sub::Fst4,
        Sub::Fst4w,
        Sub::Jt9,
        Sub::Jt65,
        Sub::Q65a30,
        Sub::Q65a60,
        Sub::Msk144,
    ];

    /// `FT8`, `FT4`, `WSPR`, `FST4-60`, `FST4W-120`, `JT9`, `JT65`,
    /// `Q65-30A`, `Q65-60A`, `MSK144`.
    pub fn name(self) -> &'static str {
        match self {
            Sub::Ft8 => "FT8",
            Sub::Ft4 => "FT4",
            Sub::Wspr => "WSPR",
            Sub::Fst4 => "FST4-60",
            Sub::Fst4w => "FST4W-120",
            Sub::Jt9 => "JT9",
            Sub::Jt65 => "JT65",
            Sub::Q65a30 => "Q65-30A",
            Sub::Q65a60 => "Q65-60A",
            Sub::Msk144 => "MSK144",
        }
    }

    /// The key of its box and its Report counter: `ft8`, `ft4`, `wspr`,
    /// `fst4`, `fst4w`, `jt9`, `jt65`, `q65a30`, `q65a60`, `msk144`.
    pub fn key(self) -> &'static str {
        match self {
            Sub::Ft8 => "ft8",
            Sub::Ft4 => "ft4",
            Sub::Wspr => "wspr",
            Sub::Fst4 => "fst4",
            Sub::Fst4w => "fst4w",
            Sub::Jt9 => "jt9",
            Sub::Jt65 => "jt65",
            Sub::Q65a30 => "q65a30",
            Sub::Q65a60 => "q65a60",
            Sub::Msk144 => "msk144",
        }
    }

    /// The name, or `FST4`, `FST4W`, `FST4-60A`, `Q65` (30 A) as WSJT-X's
    /// list writes them.
    pub fn parse(s: &str) -> Option<Sub> {
        let s = s.trim();
        Sub::ALL
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(s))
            .or_else(|| match s.to_ascii_uppercase().as_str() {
                "FST4" | "FST4-60A" => Some(Sub::Fst4),
                "FST4W" => Some(Sub::Fst4w),
                "Q65" => Some(Sub::Q65a30),
                _ => None,
            })
    }

    /// The decoder's mode, which also cuts the slots (MSK144, not one of
    /// `mfsk-core`'s slot modes, takes FT8's 15 s slots and its own
    /// decoder).
    pub fn mode(self) -> Mode {
        match self {
            Sub::Ft8 | Sub::Msk144 => Mode::Ft8,
            Sub::Ft4 => Mode::Ft4,
            Sub::Wspr => Mode::Wspr,
            Sub::Fst4 => Mode::Fst4S60,
            Sub::Fst4w => Mode::Fst4W120,
            Sub::Jt9 => Mode::Jt9,
            Sub::Jt65 => Mode::Jt65,
            Sub::Q65a30 => Mode::Q65A30,
            Sub::Q65a60 => Mode::Q65A60,
        }
    }

    /// The slot (s).
    pub fn period_s(self) -> f64 {
        match self {
            Sub::Ft8 | Sub::Msk144 => 15.0,
            Sub::Ft4 => 7.5,
            Sub::Wspr | Sub::Fst4w => 120.0,
            Sub::Q65a30 => 30.0,
            Sub::Fst4 | Sub::Jt9 | Sub::Jt65 | Sub::Q65a60 => 60.0,
        }
    }

    /// Whether its DT tells the clock (FT8 and FT4: the clock check).
    pub fn tells_clock(self) -> bool {
        matches!(self, Sub::Ft8 | Sub::Ft4)
    }
}

/// An IARU region.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Region {
    #[default]
    R1,
    R2,
    R3,
}

impl Region {
    fn bit(self) -> u8 {
        match self {
            Region::R1 => 1,
            Region::R2 => 2,
            Region::R3 => 4,
        }
    }
}

/// A channel: a dial frequency (Hz, USB) and the mode heard above it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Dial {
    pub hz: f64,
    pub sub: Sub,
}

impl Dial {
    pub const fn new(hz: f64, sub: Sub) -> Self {
        Self { hz, sub }
    }

    /// `FT8 14074` (kHz, decimals only where needed): the profile's form.
    pub fn name(&self) -> String {
        let s = format!("{:.3}", self.hz / 1000.0);
        let k = s.trim_end_matches('0').trim_end_matches('.');
        format!("{} {k}", self.sub.name())
    }

    /// From `FT8 14074`, `wspr 14095.6` (kHz).
    pub fn parse(s: &str) -> Option<Self> {
        let (m, f) = s.trim().split_once(char::is_whitespace)?;
        let khz: f64 = f.trim().trim_end_matches("kHz").trim().parse().ok()?;
        let sub = Sub::parse(m)?;
        (khz.is_finite() && (100.0..=1_000_000.0).contains(&khz))
            .then(|| Dial::new((khz * 1000.0).round(), sub))
    }

    fn same(&self, o: &Dial) -> bool {
        self.sub == o.sub && (self.hz - o.hz).abs() < 1.0
    }
}

/// Every region.
const ALL: u8 = 7;

/// WSJT-X's built-in dials (`models/FrequencyList.cpp`, read 2026-12-18),
/// 2200 m to 2 m, with the regions each is for; 60 m's two are the common
/// ones (WSJT-X lists none there).
const BUILTIN: &[(u64, Sub, u8)] = &[
    (1_840_000, Sub::Ft8, ALL),
    (3_573_000, Sub::Ft8, ALL),
    (5_357_000, Sub::Ft8, ALL),
    (7_074_000, Sub::Ft8, ALL),
    (10_136_000, Sub::Ft8, ALL),
    (14_074_000, Sub::Ft8, ALL),
    (18_100_000, Sub::Ft8, ALL),
    (21_074_000, Sub::Ft8, ALL),
    (24_915_000, Sub::Ft8, ALL),
    (28_074_000, Sub::Ft8, ALL),
    (50_313_000, Sub::Ft8, ALL),
    (50_323_000, Sub::Ft8, ALL),
    (70_154_000, Sub::Ft8, 1),
    (144_174_000, Sub::Ft8, ALL),
    (3_575_000, Sub::Ft4, ALL),
    (3_568_000, Sub::Ft4, 4),
    (7_047_500, Sub::Ft4, ALL),
    (10_140_000, Sub::Ft4, ALL),
    (14_080_000, Sub::Ft4, ALL),
    (18_104_000, Sub::Ft4, ALL),
    (21_140_000, Sub::Ft4, ALL),
    (24_919_000, Sub::Ft4, ALL),
    (28_180_000, Sub::Ft4, ALL),
    (50_318_000, Sub::Ft4, ALL),
    (144_170_000, Sub::Ft4, ALL),
    (136_000, Sub::Wspr, ALL),
    (474_200, Sub::Wspr, ALL),
    (1_836_600, Sub::Wspr, ALL),
    (3_568_600, Sub::Wspr, ALL),
    (5_287_200, Sub::Wspr, ALL),
    (7_038_600, Sub::Wspr, ALL),
    (10_138_700, Sub::Wspr, ALL),
    (14_095_600, Sub::Wspr, ALL),
    (18_104_600, Sub::Wspr, ALL),
    (21_094_600, Sub::Wspr, ALL),
    (24_924_600, Sub::Wspr, ALL),
    (28_124_600, Sub::Wspr, ALL),
    (50_293_000, Sub::Wspr, 6),
    (70_091_000, Sub::Wspr, 1),
    (144_489_000, Sub::Wspr, ALL),
    // the later modes (71.20), WSJT-X's list to 2 m
    (136_000, Sub::Fst4, ALL),
    (474_200, Sub::Fst4, ALL),
    (1_839_000, Sub::Fst4, ALL),
    (136_000, Sub::Fst4w, ALL),
    (474_200, Sub::Fst4w, ALL),
    (1_836_800, Sub::Fst4w, ALL),
    (3_568_600, Sub::Fst4w, ALL),
    (7_038_600, Sub::Fst4w, ALL),
    (10_138_700, Sub::Fst4w, ALL),
    (14_095_600, Sub::Fst4w, ALL),
    (18_104_600, Sub::Fst4w, ALL),
    (21_094_600, Sub::Fst4w, ALL),
    (24_924_600, Sub::Fst4w, ALL),
    (28_124_600, Sub::Fst4w, ALL),
    (50_293_000, Sub::Fst4w, 6),
    (70_091_000, Sub::Fst4w, 1),
    (144_489_000, Sub::Fst4w, ALL),
    (136_000, Sub::Jt9, ALL),
    (474_200, Sub::Jt9, ALL),
    (1_839_000, Sub::Jt9, ALL),
    (3_572_000, Sub::Jt9, ALL),
    (5_357_000, Sub::Jt9, ALL),
    (7_078_000, Sub::Jt9, ALL),
    (10_140_000, Sub::Jt9, ALL),
    (14_078_000, Sub::Jt9, ALL),
    (18_104_000, Sub::Jt9, ALL),
    (21_078_000, Sub::Jt9, ALL),
    (24_919_000, Sub::Jt9, ALL),
    (28_078_000, Sub::Jt9, ALL),
    (50_312_000, Sub::Jt9, ALL),
    (70_104_000, Sub::Jt9, 1),
    (1_838_000, Sub::Jt65, ALL),
    (3_570_000, Sub::Jt65, ALL),
    (5_357_000, Sub::Jt65, ALL),
    (7_076_000, Sub::Jt65, ALL),
    (10_138_000, Sub::Jt65, ALL),
    (14_076_000, Sub::Jt65, ALL),
    (18_102_000, Sub::Jt65, ALL),
    (21_076_000, Sub::Jt65, ALL),
    (24_917_000, Sub::Jt65, ALL),
    (28_076_000, Sub::Jt65, ALL),
    (50_276_000, Sub::Jt65, 6),
    (50_310_000, Sub::Jt65, ALL),
    (70_102_000, Sub::Jt65, 1),
    (144_120_000, Sub::Jt65, ALL),
    // Q65: the EME dials 60 s A, the others 30 s A
    (50_211_000, Sub::Q65a60, ALL),
    (50_275_000, Sub::Q65a30, ALL),
    (144_116_000, Sub::Q65a60, ALL),
    (144_180_000, Sub::Q65a30, ALL),
    (50_380_000, Sub::Msk144, 1),
    (50_260_000, Sub::Msk144, 6),
    (70_230_000, Sub::Msk144, 1),
    (144_360_000, Sub::Msk144, 1),
    (144_150_000, Sub::Msk144, 2),
];

/// The built-in dials of a region.
pub fn builtin(region: Region) -> Vec<Dial> {
    BUILTIN
        .iter()
        .filter(|(_, _, r)| r & region.bit() != 0)
        .map(|&(hz, sub, _)| Dial::new(hz as f64, sub))
        .collect()
}

/// The built-in dials of a region and the user's (unreadable entries and
/// repeats dropped), by frequency.
pub fn all(region: Region, user: &[String]) -> Vec<Dial> {
    let mut v = builtin(region);
    for d in user.iter().filter_map(|s| Dial::parse(s)) {
        if !v.iter().any(|o| o.same(&d)) {
            v.push(d);
        }
    }
    v.sort_by(|a, b| a.hz.total_cmp(&b.hz).then(a.sub.cmp(&b.sub)));
    v
}

/// The audio a channel carries above its dial (Hz): what `rx` cuts out.
pub const AUDIO_HI_HZ: f64 = 3200.0;
/// How near the band's center a channel may come (Hz beyond its audio):
/// the center's DC is not to fall in it.
pub const CENTER_GUARD_HZ: f64 = 200.0;
/// The most channels a VFO decodes (as ALE's).
pub const MAX_CHANNELS: usize = 64;

/// What a VFO decodes, and what it cannot.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Picked {
    /// By frequency.
    pub chans: Vec<Dial>,
    /// How many were inside the span (more than `chans` past the limit).
    pub total: usize,
    /// Inside the span but with the band's center in their audio.
    pub on_center: Vec<Dial>,
}

/// The one channel of `At the VFO`: the VFO's frequency as the dial, the
/// first ticked mode (none when no mode is ticked, or it lies on the center).
pub fn at_vfo(vfo_hz: f64, subs: &[Sub], center_hz: f64, rate: f64) -> Picked {
    let Some(&sub) = subs.first() else {
        return Picked::default();
    };
    let d = Dial::new(vfo_hz, sub);
    pick(&[d], subs, vfo_hz, f64::INFINITY, center_hz, rate)
}

/// The dials of `subs` among `all` whose audio lies inside the span around
/// `vfo_hz` and inside 90 % of the band (`center_hz`, `rate`), the nearest
/// to the VFO first when there are more than [`MAX_CHANNELS`].
pub fn pick(
    all: &[Dial],
    subs: &[Sub],
    vfo_hz: f64,
    span_khz: f64,
    center_hz: f64,
    rate: f64,
) -> Picked {
    let half_span = span_khz * 500.0;
    let half_band = 0.45 * rate;
    let mut out = Picked::default();
    let mut inside: Vec<Dial> = Vec::new();
    for d in all.iter().filter(|d| subs.contains(&d.sub)) {
        let (lo, hi) = (d.hz, d.hz + AUDIO_HI_HZ);
        let fits = lo >= vfo_hz - half_span
            && hi <= vfo_hz + half_span
            && lo >= center_hz - half_band
            && hi <= center_hz + half_band;
        if !fits || inside.iter().any(|o| o.same(d)) {
            continue;
        }
        if center_hz > lo - CENTER_GUARD_HZ && center_hz < hi + CENTER_GUARD_HZ {
            out.on_center.push(*d);
        } else {
            inside.push(*d);
        }
    }
    out.total = inside.len();
    if inside.len() > MAX_CHANNELS {
        inside.sort_by(|a, b| (a.hz - vfo_hz).abs().total_cmp(&(b.hz - vfo_hz).abs()));
        inside.truncate(MAX_CHANNELS);
    }
    inside.sort_by(|a, b| a.hz.total_cmp(&b.hz).then(a.sub.cmp(&b.sub)));
    out.chans = inside;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dials_print_and_parse() {
        assert_eq!(Dial::new(14_074_000.0, Sub::Ft8).name(), "FT8 14074");
        assert_eq!(Dial::new(14_095_600.0, Sub::Wspr).name(), "WSPR 14095.6");
        assert_eq!(
            Dial::parse("wspr 14095.6"),
            Some(Dial::new(14_095_600.0, Sub::Wspr))
        );
        assert_eq!(
            Dial::parse(" FT4  7047.5 kHz"),
            Some(Dial::new(7_047_500.0, Sub::Ft4))
        );
        assert_eq!(Dial::parse("JT8 14078"), None);
        assert_eq!(Dial::parse("FT8"), None);
        assert_eq!(Dial::parse("FT8 x"), None);
    }

    #[test]
    fn the_later_modes_have_their_dials_names_and_periods() {
        let r1 = builtin(Region::R1);
        let r2 = builtin(Region::R2);
        let has = |v: &[Dial], hz: f64, s: Sub| v.iter().any(|d| d.hz == hz && d.sub == s);
        assert!(has(&r1, 50_380_000.0, Sub::Msk144) && !has(&r2, 50_380_000.0, Sub::Msk144));
        assert!(has(&r2, 50_260_000.0, Sub::Msk144) && has(&r2, 144_150_000.0, Sub::Msk144));
        assert!(has(&r1, 50_211_000.0, Sub::Q65a60), "EME: 60 s A");
        assert!(has(&r1, 50_275_000.0, Sub::Q65a30));
        assert!(has(&r1, 136_000.0, Sub::Fst4) && has(&r1, 136_000.0, Sub::Fst4w));
        assert!(has(&r1, 7_078_000.0, Sub::Jt9) && has(&r1, 7_076_000.0, Sub::Jt65));
        for s in Sub::ALL {
            assert_eq!(Sub::parse(s.name()), Some(s));
            assert!(s.period_s() >= 7.5);
        }
        assert_eq!(Sub::parse("fst4w"), Some(Sub::Fst4w));
        assert_eq!(Sub::parse("Q65"), Some(Sub::Q65a30));
        assert_eq!(
            Dial::parse("FST4W 14095.6"),
            Some(Dial::new(14_095_600.0, Sub::Fst4w))
        );
        assert_eq!(Dial::new(50_211_000.0, Sub::Q65a60).name(), "Q65-60A 50211");
        assert!(Sub::Ft8.tells_clock() && !Sub::Jt65.tells_clock() && !Sub::Wspr.tells_clock());
    }

    #[test]
    fn the_built_in_dials_follow_wsjt_x_by_region() {
        let r1 = builtin(Region::R1);
        let has = |v: &[Dial], hz: f64, s: Sub| v.iter().any(|d| d.hz == hz && d.sub == s);
        assert!(has(&r1, 14_074_000.0, Sub::Ft8));
        assert!(has(&r1, 136_000.0, Sub::Wspr), "2200 m WSPR is 136.000 kHz");
        assert!(has(&r1, 70_091_000.0, Sub::Wspr), "4 m in Region 1");
        assert!(
            !has(&r1, 50_293_000.0, Sub::Wspr),
            "6 m WSPR is Regions 2 and 3"
        );
        let r2 = builtin(Region::R2);
        assert!(has(&r2, 50_293_000.0, Sub::Wspr));
        assert!(!has(&r2, 70_154_000.0, Sub::Ft8));
        assert!(!has(&r2, 3_568_000.0, Sub::Ft4), "FT4 3568 is Region 3's");
    }

    #[test]
    fn the_users_dials_join_the_built_in_ones_once() {
        let v = all(
            Region::R1,
            &[
                "FT8 14074".into(),
                "FT8 14090".into(),
                "FT8 14090".into(),
                "x".into(),
            ],
        );
        assert_eq!(
            v.iter()
                .filter(|d| d.hz == 14_074_000.0 && d.sub == Sub::Ft8)
                .count(),
            1
        );
        assert_eq!(v.iter().filter(|d| d.hz == 14_090_000.0).count(), 1);
        assert!(v.windows(2).all(|w| w[0].hz <= w[1].hz), "by frequency");
    }

    #[test]
    fn a_vfo_on_20_m_decodes_the_bands_dials_of_its_modes() {
        let all = builtin(Region::R1);
        // 2 MHz around 14.25 MHz, the VFO on 14.074 with a 400 kHz span
        let p = pick(
            &all,
            &Sub::ALL,
            14_074_000.0,
            400.0,
            14_250_000.0,
            2_000_000.0,
        );
        let names: Vec<String> = p.chans.iter().map(Dial::name).collect();
        assert_eq!(
            names,
            [
                "FT8 14074",
                "JT65 14076",
                "JT9 14078",
                "FT4 14080",
                "WSPR 14095.6",
                "FST4W-120 14095.6"
            ]
        );
        assert_eq!(p.total, 6);
        let only = pick(
            &all,
            &[Sub::Wspr],
            14_074_000.0,
            400.0,
            14_250_000.0,
            2_000_000.0,
        );
        assert_eq!(only.chans.len(), 1);
        assert_eq!(only.chans[0].sub, Sub::Wspr);
    }

    #[test]
    fn a_dial_with_the_center_in_its_audio_is_not_decoded() {
        let all = builtin(Region::R1);
        // the center at 14.0966 MHz: inside WSPR's audio
        let p = pick(
            &all,
            &Sub::ALL,
            14_090_000.0,
            100.0,
            14_096_600.0,
            250_000.0,
        );
        assert!(p.chans.iter().all(|d| d.hz != 14_095_600.0));
        assert_eq!(
            p.on_center,
            [
                Dial::new(14_095_600.0, Sub::Wspr),
                Dial::new(14_095_600.0, Sub::Fst4w)
            ]
        );
        // just above its audio and the guard: decoded
        let p = pick(
            &all,
            &Sub::ALL,
            14_090_000.0,
            100.0,
            14_099_100.0,
            250_000.0,
        );
        assert!(p.chans.iter().any(|d| d.sub == Sub::Wspr));
    }

    #[test]
    fn dials_outside_the_band_or_the_span_are_left_out() {
        let all = builtin(Region::R1);
        // 250 kHz around 14.25 MHz: 20 m's dials lie below 90 % of the band
        let p = pick(
            &all,
            &Sub::ALL,
            14_250_000.0,
            2000.0,
            14_250_000.0,
            250_000.0,
        );
        assert!(p.chans.is_empty());
        // a 10 kHz span on 14.074: FT8 only of FT8, FT4 and WSPR
        let p = pick(
            &all,
            &[Sub::Ft8, Sub::Ft4, Sub::Wspr],
            14_075_000.0,
            10.0,
            14_250_000.0,
            2_000_000.0,
        );
        assert_eq!(p.chans, [Dial::new(14_074_000.0, Sub::Ft8)]);
    }

    #[test]
    fn at_the_vfo_is_one_channel_of_the_first_mode() {
        let p = at_vfo(7_074_000.0, &[Sub::Ft8, Sub::Wspr], 7_100_000.0, 250_000.0);
        assert_eq!(p.chans, [Dial::new(7_074_000.0, Sub::Ft8)]);
        assert!(
            at_vfo(7_074_000.0, &[], 7_100_000.0, 250_000.0)
                .chans
                .is_empty()
        );
    }

    #[test]
    fn past_the_limit_the_nearest_dials_are_kept() {
        let many: Vec<Dial> = (0..100)
            .map(|i| Dial::new(14_000_000.0 + 5000.0 * i as f64, Sub::Ft8))
            .collect();
        let p = pick(
            &many,
            &[Sub::Ft8],
            14_250_000.0,
            2000.0,
            13_000_000.0,
            6_000_000.0,
        );
        assert_eq!(p.total, 100);
        assert_eq!(p.chans.len(), MAX_CHANNELS);
        let near = p
            .chans
            .iter()
            .map(|d| (d.hz - 14_250_000.0).abs())
            .fold(0.0, f64::max);
        assert!(near <= 32.0 * 5000.0 + 1.0, "the farthest kept: {near}");
    }
}
