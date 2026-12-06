//! A real reception through the RTTY type's processor (0.4.29): DWD's
//! Hamburg weather broadcast DDH7 on 7646 kHz, 50 Bd 450 Hz (mark the lower tone, normal), a
//! five minute minimized baseband at 3906 Hz (the VFO on the centre).
//!
//! `cargo test --release --test rtty_dwd -- --ignored`
//! (the file: `$RTTY_DWD_WAV`, default the user's archive).

use num_complex::Complex32;
use shellsdr::source::file::IqReader;
use shellsdr::vfo::types::rtty::{PAIR, REVERSE, RttyType};
use shellsdr::vfo::types::{DataItem, Settings, VfoType};

fn wav() -> std::path::PathBuf {
    std::env::var_os("RTTY_DWD_WAV").map_or_else(
        || "/media/Multimedia/SWLING/20261130-095330_baseband_7646000Hz-DWD-DDH7-RTTY.wav".into(),
        Into::into,
    )
}

fn decode(reverse: bool) -> (String, f32) {
    let mut r = IqReader::open(&wav()).expect("the recording");
    let rate = f64::from(r.meta().sample_rate);
    let mut s = Settings::new();
    s.insert(PAIR.into(), "50/450".into());
    s.insert(REVERSE.into(), reverse.into());
    RttyType.normalize(&mut s, None);
    let mut p = RttyType.build_processor(&s, rate, 0.0);
    let mut buf = vec![Complex32::new(0.0, 0.0); 4096];
    let (mut text, mut snr) = (String::new(), 0.0f32);
    loop {
        let n = r.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        p.process(&buf[..n]);
        for it in p.take_data() {
            if let DataItem::RttyText {
                text: t, snr_db, ..
            } = it
            {
                text.push_str(&t);
                snr = snr.max(snr_db);
            }
        }
    }
    (text, snr)
}

#[test]
#[ignore = "needs the DWD recording"]
fn dwd_hamburg_50_450_decodes() {
    let (text, snr) = decode(false);
    for line in [
        "CQ CQ CQ DE DDK2 DDH7 DDK9",
        "FREQUENCIES   4583 KHZ   7646 KHZ   10100.8 KHZ",
        "ISSUED BY MARINE WEATHER SERVICE HAMBURG",
        "30.11.26, 00 UTC:",
        "A LOW 1014 UKRAINE MOVES A BIT TO THE NORTH WHILE",
        "MO 30. 12Z: S-SW     7     9   5  M RAIN   //",
    ] {
        assert!(text.contains(line), "{line:?} missing in\n{text}");
    }
    assert!(snr > 25.0, "{snr}");
    // the other tone sense reads none of it
    let (wrong, _) = decode(true);
    assert!(!wrong.contains("WEATHER"), "{wrong}");
}
