//! How to listen to an EiBi station (spec 54.13): the VFO type and, for
//! Voice, the mode.
//!
//! EiBi says it only now and then: `USB` / `LSB` in the days column (its
//! README: "USB - Upper Side Band (default for utility voice
//! transmissions)"), and the special "languages" `-CW`, `-TY`, `-HF`, `-TS`.
//! The B26 files name no mode for any utility station (Shannon Aeradio,
//! the coast stations), so the rest is inferred, in this order: a decoder
//! the name names (fax, RTTY, NAVTEX, HFDL, ALE, DIGITAL = DRM); a mode the
//! name names; words of a utility (Volmet, Coastguard, Navy...) or of a
//! broadcaster (Voice of, Int., pirate...); a coast station's name
//! (`Reykjavik Radio`, `Romaradio IAR`) out of the broadcast bands; and
//! last the band: the ITU
//! maritime and aeronautical mobile bands are utility voice in USB,
//! everything else (the broadcast bands, time signals) AM.

use crate::vfo::model::Mode;
use crate::vfo::types;

/// How a station is received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tuning {
    /// Listened to: the Voice type in this mode.
    Voice(Mode),
    /// Weather fax: the FAX type.
    Fax,
    /// DWD and other weather teletype: the RTTY type.
    Rtty,
    /// The NAVTEX type.
    Navtex,
    /// An HFDL ground station: the HFDL type.
    Hfdl,
    /// A DRM broadcast (EiBi: `DIGITAL` in the name): the DRM type.
    Drm,
    /// A 2G ALE channel (`ALE` in the name, 0.6.0): the ALE type.
    Ale,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning::Voice(Mode::Am)
    }
}

impl Tuning {
    /// The VFO type's id.
    pub fn vfo_type(self) -> &'static str {
        match self {
            Tuning::Voice(_) => types::VOICE,
            Tuning::Fax => types::FAX,
            Tuning::Rtty => types::RTTY,
            Tuning::Navtex => types::NAVTEX,
            Tuning::Hfdl => types::HFDL,
            Tuning::Drm => types::DRM,
            Tuning::Ale => types::ALE,
        }
    }

    /// For the details and the list: the mode, or the type.
    pub fn label(self) -> &'static str {
        match self {
            Tuning::Voice(m) => m.label(),
            Tuning::Fax => "FAX",
            Tuning::Rtty => "RTTY",
            Tuning::Navtex => "NAVTEX",
            Tuning::Hfdl => "HFDL",
            Tuning::Drm => "DRM",
            Tuning::Ale => "ALE",
        }
    }

    /// The Voice mode to listen in when the type is not usable here (its
    /// library missing): a fax or teletype is heard in USB.
    pub fn voice_mode(self) -> Mode {
        match self {
            Tuning::Voice(m) => m,
            Tuning::Drm => Mode::Am,
            _ => Mode::Usb,
        }
    }
}

/// What a line of the schedule says itself: `USB` / `LSB` in the days,
/// Morse, time signals, HFDL; teletype is heard in USB.
pub fn explicit(days: &str, lang: &str) -> Option<Tuning> {
    match (days, lang) {
        ("USB", _) => Some(Tuning::Voice(Mode::Usb)),
        ("LSB", _) => Some(Tuning::Voice(Mode::Lsb)),
        (_, "-CW") => Some(Tuning::Voice(Mode::Cw)),
        (_, "-HF") => Some(Tuning::Hfdl),
        (_, "-TS") => Some(Tuning::Voice(Mode::Am)),
        // the name may say more (RTTY, fax): see `infer`
        (_, "-TY") => None,
        _ => None,
    }
}

/// Words of a utility station's name: utility voice, USB.
const UTILITY: &[&str] = &[
    "volmet",
    "aeradio",
    "coastguard",
    "coastgd",
    "uscg",
    "wx",
    "navy",
    "ny",
    "military",
    "kystradio",
    "maritime",
    "marine",
    "meteo",
    "meterolog",
    "control",
    "rescue",
    "spy",
    "numbers",
    "ldoc",
    "comms",
    "marker",
    "teleswitch",
    "harbor",
    "information",
    "messages",
    "met",
];

/// Words of a broadcaster's name (also out of the broadcast bands): AM.
const BROADCAST: &[&str] = &[
    "voice",
    "sound",
    "int",
    "pirate",
    "pirates",
    "jammer",
    "firedrake",
    "buzzer",
    "squeaky",
    "free",
    "febc",
    "tv",
    "rtv",
    "bc",
    "shortwave",
    "preacher",
    "world",
];

/// The broadcast bands (kHz, from-to), LW to 11 m, with the edges stations
/// use beyond the allocations: no coast station is in them.
const BROADCAST_KHZ: &[(f64, f64)] = &[
    (148.5, 283.5),
    (526.5, 1711.0),
    (2300.0, 2500.0),
    (3200.0, 3400.0),
    (3900.0, 4000.0),
    (4750.0, 5110.0),
    (5800.0, 6200.0),
    (7200.0, 7600.0),
    (9300.0, 9950.0),
    (11550.0, 12150.0),
    (13550.0, 13900.0),
    (15000.0, 15850.0),
    (17450.0, 17950.0),
    (18850.0, 19050.0),
    (21400.0, 21900.0),
    (25600.0, 26100.0),
];

/// Whether `khz` lies in a broadcast band.
pub fn in_broadcast_band(khz: f64) -> bool {
    BROADCAST_KHZ.iter().any(|&(a, b)| khz >= a && khz <= b)
}

/// The ITU maritime and aeronautical mobile (R) bands (kHz, from-to) with
/// the MF coast band: utility voice is USB there.
const MOBILE_KHZ: &[(f64, f64)] = &[
    (1606.5, 2850.0),
    (2850.0, 3155.0),
    (3400.0, 3500.0),
    (4063.0, 4438.0),
    (4650.0, 4750.0),
    (5450.0, 5730.0),
    (6200.0, 6525.0),
    (6525.0, 6765.0),
    (8100.0, 8815.0),
    (8815.0, 9040.0),
    (10005.0, 10100.0),
    (11175.0, 11400.0),
    (12230.0, 13200.0),
    (13260.0, 13360.0),
    (16360.0, 17410.0),
    (17900.0, 17970.0),
    (18780.0, 18900.0),
    (19680.0, 19800.0),
    (21924.0, 22855.0),
    (25070.0, 25210.0),
];

/// Whether `khz` lies in a maritime or aeronautical mobile band.
pub fn in_mobile_band(khz: f64) -> bool {
    MOBILE_KHZ.iter().any(|&(a, b)| khz >= a && khz < b)
}

/// The tuning of a station without a mode in its lines (`lang`: the
/// special language of its lines, if any).
pub fn infer(khz: f64, name: &str, lang: &str) -> Tuning {
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let any = |list: &[&str]| words.iter().any(|w| list.contains(w));
    if has("fax") || has("wefax") || has("meteofax") {
        return Tuning::Fax;
    }
    if has("navtex") {
        return Tuning::Navtex;
    }
    if has("rtty") {
        return Tuning::Rtty;
    }
    if has("hfdl") {
        return Tuning::Hfdl;
    }
    if has("ale") {
        return Tuning::Ale;
    }
    if lang == "-TY" {
        // other teletype (SITOR, military): heard in USB
        return Tuning::Voice(Mode::Usb);
    }
    if has("digital") {
        return Tuning::Drm;
    }
    if has("usb") {
        return Tuning::Voice(Mode::Usb);
    }
    if has("lsb") {
        return Tuning::Voice(Mode::Lsb);
    }
    if has("am") {
        return Tuning::Voice(Mode::Am);
    }
    if any(UTILITY) || lower.contains("air force") {
        return Tuning::Voice(Mode::Usb);
    }
    if any(BROADCAST)
        || lower.contains("trans world")
        || words
            .first()
            .is_some_and(|w| matches!(*w, "radio" | "r" | "rádio"))
    {
        return Tuning::Voice(Mode::Am);
    }
    if coast_station(&words) && !in_broadcast_band(khz) {
        return Tuning::Voice(Mode::Usb);
    }
    if in_mobile_band(khz) {
        Tuning::Voice(Mode::Usb)
    } else {
        Tuning::Voice(Mode::Am)
    }
}

/// `<Place> Radio`, `<Place> Radio XVG` (a call or a letter after it),
/// `Romaradio IAR`, `Puerto Montt R.`: a coast or aeronautical station.
fn coast_station(words: &[&str]) -> bool {
    let Some(i) = words
        .iter()
        .rposition(|w| *w == "radio" || w.ends_with("radio") || *w == "r")
    else {
        return false;
    };
    // something before it, and after it at most a call or a letter
    let after = &words[i + 1..];
    (i > 0 || words[i] != "radio")
        && after.len() <= 1
        && after
            .iter()
            .all(|w| w.len() <= 4 && w.chars().all(|c| c.is_ascii_alphabetic() || c == '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(khz: f64, name: &str) -> Tuning {
        infer(khz, name, "")
    }

    const USB: Tuning = Tuning::Voice(Mode::Usb);
    const AM: Tuning = Tuning::Voice(Mode::Am);

    #[test]
    fn utility_voice_is_usb() {
        // the B26 file's utility stations, none of them marked USB
        for (khz, name) in [
            (2860.0, "Shannon Aeradio I"),
            (3413.0, "Shannon Volmet"),
            (1852.0, "Romaradio IAR"),
            (2598.0, "VOK Labrador Coastguard"),
            (8764.0, "NMN USCG Chesapeake"),
            (13270.0, "Tokyo Volmet x10,x40"),
            (8728.0, "Reykjavik Radio"),
            (8291.0, "Hai Phong Radio XVG"),
            (7903.0, "Ben Thuy Radio"),
            (4417.0, "CBP Puerto Montt R."),
            (6215.0, "Telenor Kystradio North"),
            (5753.0, "E11 Polish Spy Numbers"),
            (8992.0, "US Air Force Messages"),
            (12579.0, "Olimpia Radio"),
            (4426.0, "KPH Rio Vista, CA"),
        ] {
            assert_eq!(t(khz, name), USB, "{name}");
        }
    }

    #[test]
    fn broadcasters_are_am_also_out_of_band() {
        for (khz, name) in [
            (6070.0, "Radio Habana Cuba"),
            (10600.0, "Sound of Hope"),
            (7570.0, "Voice of America"),
            (5130.0, "WBCQ The Planet"),
            (9265.0, "WINB"),
            (6450.0, "Free North Korea Radio"),
            (6925.0, "Various pirates"),
            (6600.0, "Trans World Radio"),
            (9420.0, "Radio Slovakia Int."),
            (6030.0, "AD149 AM (Pirate)"),
            (6070.0, "Channel 292"),
            (9650.0, "KBS World Radio"),
            (6040.0, "China National Radio"),
            (15460.0, "IBRA Radio"),
        ] {
            assert_eq!(t(khz, name), AM, "{name}");
        }
    }

    #[test]
    fn decoders_by_the_name() {
        assert_eq!(t(3855.0, "DWD Pinneberg Met Fax"), Tuning::Fax);
        assert_eq!(t(8682.0, "NMF Fax Boston MA"), Tuning::Fax);
        assert_eq!(t(10100.8, "DWD 1 Pinneberg RTTY"), Tuning::Rtty);
        assert_eq!(t(518.0, "NMF NAVTEX Boston MA"), Tuning::Navtex);
        assert_eq!(t(8977.0, "Shannon HFDL (ID7)"), Tuning::Hfdl);
        assert_eq!(t(11226.0, "HFGCS ALE Lajes"), Tuning::Ale);
        assert_eq!(Tuning::Ale.vfo_type(), crate::vfo::types::ALE);
        assert_eq!(Tuning::Ale.voice_mode(), Mode::Usb, "heard in USB");
        assert_eq!(t(15785.0, "Radio Romania DIGITAL"), Tuning::Drm);
        assert_eq!(t(12577.0, "Armor French Ny USB/FSK"), USB);
        assert_eq!(infer(8416.5, "XSQ Guangzhou Radio", "-TY"), USB);
        assert_eq!(infer(3855.0, "DWD Pinneberg Met Fax", "-TY"), Tuning::Fax);
    }

    #[test]
    fn the_lines_marks() {
        assert_eq!(explicit("USB", "E"), Some(USB));
        assert_eq!(explicit("", "-CW"), Some(Tuning::Voice(Mode::Cw)));
        assert_eq!(explicit("", "-HF"), Some(Tuning::Hfdl));
        assert_eq!(explicit("", "-TS"), Some(AM));
        assert_eq!(explicit("", "-TY"), None);
        assert_eq!(explicit("", "E"), None);
    }
}
