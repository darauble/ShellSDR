//! The channel front end's conditioning on the decoders (spec 72.3, 72.8):
//! RTTY, NAVTEX and DSC decoded through their real processors from
//! synthesized band IQ at several signal-to-noise ratios, in plain noise and
//! in noise with impulses, with the conditioning off, the noise blanker,
//! IF NR, and both.
//!
//! `cargo run --release --example cond_bench [seconds_per_point]`
//!
//! The SNR is the signal's power over the noise in 500 Hz. RTTY and NAVTEX
//! print the character error rate (edit distance over the text's length),
//! DSC the calls decoded right out of those sent.

use num_complex::Complex32;
use serde_json::json;
use shellsdr::vfo::front::Conditioning;
use shellsdr::vfo::types::dsc::DscProcessor;
use shellsdr::vfo::types::navtex::NavtexProcessor;
use shellsdr::vfo::types::rtty::{RttyProcessor, config};
use shellsdr::vfo::types::{DataItem, Settings, VfoProcessor, VfoType};

const RATE: f64 = 62_500.0;

/// A small deterministic Gaussian source.
struct Rng(u64);
impl Rng {
    fn uniform(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.uniform().ln()).sqrt() * (std::f64::consts::TAU * self.uniform()).cos()
    }
}

/// `sig` (power 1) plus complex noise at `snr_db` in 500 Hz, and with
/// `impulses` 20 bursts a second, 0.2 ms each, about 50 dB above the
/// signal (ignition or a switching supply: tens of dB above the noise in
/// the channel).
fn noisy(sig: &[Complex32], snr_db: f64, impulses: bool, seed: u64) -> Vec<Complex32> {
    let mut r = Rng(seed | 1);
    let n0 = 1.0 / (10f64.powf(snr_db / 10.0) * 500.0);
    let sigma = (n0 * RATE / 2.0).sqrt();
    let burst = (0.0002 * RATE) as usize;
    let mut out: Vec<Complex32> = sig
        .iter()
        .map(|s| s + Complex32::new((sigma * r.gauss()) as f32, (sigma * r.gauss()) as f32))
        .collect();
    if impulses {
        let every = (RATE / 20.0) as usize;
        let mut at = (r.uniform() * every as f64) as usize;
        while at + burst < out.len() {
            let a = 316.0 * (0.5 + r.uniform());
            for z in &mut out[at..at + burst] {
                let ph = std::f64::consts::TAU * r.uniform();
                *z += Complex32::new((a * ph.cos()) as f32, (a * ph.sin()) as f32);
            }
            at += (every as f64 * (0.5 + r.uniform())) as usize;
        }
    }
    out
}

fn settings(cond: &str) -> Settings {
    let mut s = Settings::new();
    s.insert("nb".into(), json!(cond.contains("NB")));
    s.insert("nr".into(), json!(cond.contains("NR")));
    s
}

/// The data a type's processor gives for `iq` (blocks of 10 ms).
/// The data `p` gives for `iq` (blocks of 10 ms). The processors are made
/// directly, so IF NR can be measured on them though the types do not
/// offer it (spec 72.8).
fn decode(mut p: Box<dyn VfoProcessor>, iq: &[Complex32]) -> Vec<DataItem> {
    let mut out = Vec::new();
    let mut peak = 0f32;
    for b in iq.chunks((RATE / 100.0) as usize) {
        p.process(b);
        peak = p.channel_iq().0.iter().fold(peak, |m, z| m.max(z.norm()));
        out.extend(p.take_data());
    }
    if std::env::var("PEAK").is_ok() {
        eprintln!("channel peak {peak:.1}");
    }
    // a second of silence-free noise tail is in `iq`; flush what is held
    p.finish();
    out.extend(p.take_data());
    out
}

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb))
                .min(prev[j + 1] + 1)
                .min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

/// The best-matching stretch of `got` against `want`: the error rate (%).
fn cer(want: &str, got: &str) -> f64 {
    let got: String = got.chars().filter(|c| !c.is_control()).collect();
    let got = got.trim();
    // the receiver may print some noise before the text: try each start
    let starts: Vec<usize> = got.char_indices().map(|(i, _)| i).take(40).collect();
    let best = starts
        .iter()
        .map(|&i| distance(want, &got[i..]))
        .chain(std::iter::once(distance(want, got)))
        .min()
        .unwrap_or(want.len());
    100.0 * best as f64 / want.chars().count() as f64
}

fn text(items: &[DataItem]) -> String {
    items
        .iter()
        .filter_map(|i| match i {
            DataItem::RttyText { text, .. } | DataItem::NavtexText { text, .. } => {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect()
}

const CONDS: [&str; 4] = ["off", "NB", "NR", "NB+NR"];

fn table(name: &str, snrs: &[f64], unit: &str, mut point: impl FnMut(f64, bool, &str) -> f64) {
    for impulses in [false, true] {
        println!(
            "\n{name}, {} ({unit})",
            if impulses {
                "noise and impulses"
            } else {
                "noise"
            }
        );
        print!("{:>8}", "SNR dB");
        for c in CONDS {
            print!("{c:>9}");
        }
        println!();
        for &snr in snrs {
            print!("{snr:>8.0}");
            for c in CONDS {
                print!("{:>9.1}", point(snr, impulses, c));
            }
            println!();
        }
    }
}

fn main() {
    let secs: f64 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30.0);
    let pad = |mut v: Vec<Complex32>| {
        let tail = vec![Complex32::default(); RATE as usize];
        v.extend(tail);
        v
    };
    let sentence = "THE QUICK BROWN FOX JUMPS OVER THE LAZY DOG 0123456789 ";

    // RTTY 45.45/170 at about 6 characters a second
    let rtty_t = shellsdr::vfo::types::rtty::RttyType;
    let pair = shellsdr::rtty::pairs::Pair::new(45.45, 170.0);
    let mut rtty_s = Settings::new();
    rtty_s.insert("pair".into(), json!(pair.name()));
    let n = ((secs * 6.0) as usize / sentence.len()).max(1);
    let want = sentence.repeat(n);
    let sig = pad(shellsdr::rtty::decoder::synth_iq(
        &want, pair, RATE, 0.0, 1.0,
    ));
    table(
        "RTTY 45/170",
        &[-6.0, -3.0, 0.0, 3.0, 6.0, 9.0],
        "% characters wrong",
        |snr, imp, c| {
            cer(
                want.trim(),
                &text(&decode(
                    {
                        let mut s = rtty_t.defaults();
                        s.extend(rtty_s.clone());
                        let mut p = RttyProcessor::new(RATE, 0.0, config(&s));
                        p.set_conditioning(&Conditioning::from_settings(&settings(c)));
                        Box::new(p)
                    },
                    &noisy(&sig, snr, imp, 7),
                )),
            )
        },
    );

    // NAVTEX, about 7 characters a second
    let n = ((secs * 7.0) as usize / sentence.len()).max(1);
    let want = sentence.repeat(n);
    let bits = shellsdr::navtex::sitor::encode_bits(&want);
    let sig = pad(shellsdr::navtex::sitor::synth_iq(&bits, RATE, 0.0, 1.0));
    table(
        "NAVTEX",
        &[-3.0, 0.0, 3.0, 6.0, 9.0],
        "% characters wrong",
        |snr, imp, c| {
            cer(
                want.trim(),
                &text(&decode(
                    {
                        let mut p = NavtexProcessor::new(RATE, 0.0);
                        p.set_conditioning(&Conditioning::from_settings(&settings(c)));
                        Box::new(p)
                    },
                    &noisy(&sig, snr, imp, 11),
                )),
            )
        },
    );

    // DSC: a call every 1.5 s
    const CALL: [u8; 23] = [
        120, 120, 0, 27, 11, 0, 10, 108, 35, 20, 3, 67, 50, 118, 126, 126, 126, 126, 126, 126, 126,
        117, 54,
    ];
    let calls = ((secs / 1.5) as usize).max(1);
    let mut sig = Vec::new();
    for _ in 0..calls {
        sig.extend(vec![Complex32::default(); (RATE * 0.3) as usize]);
        sig.extend(shellsdr::dsc::decoder::tx::fsk_iq(
            &shellsdr::dsc::decoder::tx::call_bits(&CALL, 20),
            RATE,
            0.0,
            1.0,
        ));
    }
    let sig = pad(sig);
    table(
        "DSC",
        &[0.0, 3.0, 6.0, 9.0, 12.0],
        &format!("calls right of {calls}"),
        |snr, imp, c| {
            decode(
                {
                    let mut p = DscProcessor::new(RATE, 0.0);
                    p.set_conditioning(&Conditioning::from_settings(&settings(c)));
                    Box::new(p)
                },
                &noisy(&sig, snr, imp, 13),
            )
            .iter()
            .filter(|i| matches!(i, DataItem::DscCall { symbols, .. } if symbols[..] == CALL[..]))
            .count() as f64
        },
    );
}
