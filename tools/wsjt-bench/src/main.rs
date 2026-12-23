//! SPECIFICATION 71.9 step 1: what one core spends on the WSJT type.
//!
//! Synthesized slots with known signals in white noise (SNR in 2500 Hz, as
//! WSJT-X), decoded by mfsk-core one slot at a time on one thread; and the
//! IQ front end (`IqReceiver`) cutting 12 kHz channels out of 2 MS/s IQ, as
//! an RSPduo's 2 MHz band. Run on the Pi with `taskset -c 0`.
//!
//!   wsjt-bench [all|ft8|ft4|wspr|iq|chan|chancheck] [repeats]

use std::time::Instant;

use num_complex::Complex32;

mod band;

use mfsk_core::decoder::default_params;
use mfsk_core::prelude::*;

// ---------- noise and signals ----------

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn unit(&mut self) -> f64 {
        ((self.next() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.unit()
    }
    fn gauss(&mut self) -> f64 {
        let (u, v) = (self.unit(), self.unit());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

const FS: f64 = 12_000.0;
const CALLS: [&str; 30] = [
    "DL1ABC", "OH2XYZ", "SP3KDE", "G4ABC", "F5XYZ", "I2QRP", "EA4AB", "LY2BOS", "ES1AQ", "YL2KL",
    "OK1DX", "HA5AB", "S51ZZ", "9A2AA", "OZ1ABC", "SM5XYZ", "LA9AB", "PA3ABC", "ON4XYZ", "HB9ABC",
    "OE1XYZ", "UR5ABC", "EI2AB", "GM3XYZ", "CT1ABC", "IK2XYZ", "DK9AB", "SV1ABC", "YO3XYZ", "LZ1AB",
];
const GRIDS: [&str; 10] = ["JO62", "KP20", "JO91", "IO91", "JN18", "JN45", "IN80", "KO24", "KO29", "KO26"];

/// A slot of `n` samples of unit-variance noise with `msgs` placed at
/// random tones, start offsets and SNRs; the texts sent.
fn make_slot(mode: Mode, msgs: &[String], snr: (f64, f64), band: (f64, f64), anchor_s: f64, dt: (f64, f64), seed: u64) -> (Vec<f32>, Vec<String>) {
    let n = mode.meta().slot_samples_12k as usize;
    let mut r = Rng(seed);
    let mut slot: Vec<f32> = (0..n).map(|_| r.gauss() as f32).collect();
    let mut sent = Vec::new();
    let nb = msgs.len();
    for (i, m) in msgs.iter().enumerate() {
        let tx = match encode(mode, m) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("encode {m:?}: {e:?}");
                continue;
            }
        };
        // Spread the tones over the band without overlaps.
        let w = (band.1 - band.0) / nb as f64;
        let f0 = band.0 + w * i as f64 + r.range(0.0, w * 0.3);
        let s_db = r.range(snr.0, snr.1);
        // Sine power A^2/2 against the noise in 2500 Hz (unit variance over 0..6 kHz).
        let a = (2.0 * (2500.0 / (FS / 2.0)) * 10f64.powf(s_db / 10.0)).sqrt() as f32;
        let frame = tx.synthesize(&TxAudio::new(FS as u32, f0 as f32).amplitude(a));
        let start = ((anchor_s + r.range(dt.0, dt.1)) * FS) as usize;
        for (k, x) in frame.iter().enumerate() {
            if let Some(s) = slot.get_mut(start + k) {
                *s += x;
            }
        }
        sent.push(tx.text().to_string());
    }
    (slot, sent)
}

fn ft_msgs(n: usize, seed: u64) -> Vec<String> {
    let mut r = Rng(seed);
    (0..n)
        .map(|i| {
            let a = CALLS[i % CALLS.len()];
            let b = CALLS[(i * 7 + 3) % CALLS.len()];
            match i % 4 {
                0 => format!("CQ {a} {}", GRIDS[i % GRIDS.len()]),
                1 => format!("{b} {a} {}", GRIDS[(i + 3) % GRIDS.len()]),
                2 => format!("{b} {a} -{:02}", (r.next() % 20) + 1),
                _ => format!("{b} {a} RR73"),
            }
        })
        .collect()
}

fn wspr_msgs(n: usize) -> Vec<String> {
    const DBM: [i32; 8] = [10, 13, 17, 20, 23, 27, 30, 37];
    (0..n).map(|i| format!("{} {} {}", CALLS[i], GRIDS[i % GRIDS.len()], DBM[i % DBM.len()])).collect()
}

// ---------- decode timing ----------

fn bench_decode(label: &str, mode: Mode, slot: &[f32], sent: &[String], depths: &[(&str, Depth)], repeats: usize) {
    let secs = slot.len() as f64 / FS;
    for (dn, d) in depths {
        let mut dec = AnyDecoder::new(mode, default_params(mode).depth(*d));
        let mut best = f64::MAX;
        let mut total = 0.0;
        let mut found = 0;
        let mut false_hits = 0;
        for _ in 0..repeats {
            dec.clear();
            let t = Instant::now();
            let res = dec.decode(&SlotInput::f32(slot));
            let ms = t.elapsed().as_secs_f64() * 1e3;
            best = best.min(ms);
            total += ms;
            found = res.rows.iter().filter(|r| sent.iter().any(|s| *s == r.decoded.text)).count();
            false_hits = res.rows.len() - found;
        }
        println!(
            "{label:<5} {dn:<6} slot {secs:>5.1} s  {:>3}/{:<3} decoded  {false_hits} other  best {best:>8.1} ms  mean {:>8.1} ms  {:>5.2} % of the slot",
            found,
            sent.len(),
            total / repeats as f64,
            100.0 * best / (secs * 1e3)
        );
    }
}

fn run_ft8(repeats: usize) {
    let msgs = ft_msgs(25, 1);
    let (slot, sent) = make_slot(Mode::Ft8, &msgs, (-21.0, 0.0), (300.0, 2800.0), 0.5, (-0.3, 1.0), 11);
    let depths = [("Fast", Depth::Fast), ("Normal", Depth::Normal), ("Deep", Depth::Deep)];
    bench_decode("FT8", Mode::Ft8, &slot, &sent, &depths, repeats);
    let (quiet, qs) = make_slot(Mode::Ft8, &msgs[..5], (-18.0, -5.0), (500.0, 2500.0), 0.5, (0.0, 0.5), 12);
    bench_decode("FT8q", Mode::Ft8, &quiet, &qs, &depths[1..2], repeats);
    let (noise, _) = make_slot(Mode::Ft8, &[], (0.0, 0.0), (0.0, 1.0), 0.5, (0.0, 0.0), 13);
    bench_decode("FT8n", Mode::Ft8, &noise, &[], &depths[1..2], repeats);
}

fn run_ft4(repeats: usize) {
    let msgs = ft_msgs(15, 2);
    let (slot, sent) = make_slot(Mode::Ft4, &msgs, (-16.0, 0.0), (300.0, 2800.0), 0.5, (-0.2, 0.5), 21);
    bench_decode("FT4", Mode::Ft4, &slot, &sent, &[("Fast", Depth::Fast), ("Normal", Depth::Normal), ("Deep", Depth::Deep)], repeats);
}

fn run_wspr(repeats: usize) {
    let msgs = wspr_msgs(12);
    let (slot, sent) = make_slot(Mode::Wspr, &msgs, (-28.0, -8.0), (1410.0, 1590.0), 1.0, (-1.0, 2.0), 31);
    bench_decode("WSPR", Mode::Wspr, &slot, &sent, &[("Normal", Depth::Normal), ("Deep", Depth::Deep)], repeats);
    let (noise, _) = make_slot(Mode::Wspr, &[], (0.0, 0.0), (0.0, 1.0), 1.0, (0.0, 0.0), 33);
    bench_decode("WSPRn", Mode::Wspr, &noise, &[], &[("Normal", Depth::Normal)], repeats);
}

// ---------- IQ front end ----------

fn run_iq() {
    const RATE: u32 = 2_000_000;
    const CENTER: f64 = 14_250_000.0;
    let secs = 10.0;
    let mut r = Rng(41);
    // One second of noise, replayed: the cost does not depend on the content.
    let block: Vec<f32> = (0..2 * RATE as usize).map(|_| (r.gauss() * 0.01) as f32).collect();
    let dials = [
        (14_074_000.0, Mode::Ft8),
        (14_080_000.0, Mode::Ft4),
        (14_095_600.0, Mode::Wspr),
        (13_500_000.0, Mode::Ft8),
        (13_600_000.0, Mode::Ft8),
        (13_700_000.0, Mode::Ft8),
        (13_800_000.0, Mode::Ft8),
        (14_350_000.0, Mode::Ft8),
        (14_400_000.0, Mode::Ft8),
        (14_500_000.0, Mode::Ft8),
        (14_600_000.0, Mode::Ft8),
        (14_700_000.0, Mode::Ft8),
    ];
    for (kind, kn) in [(Channelizer::Direct, "Direct"), (Channelizer::Pfb, "Pfb")] {
        for n in [1usize, 3, 6, 12] {
            let stream = IqStream::new(RATE, CENTER, IqSampleFormat::Cf32);
            let mut rx = IqReceiver::with_channelizer(stream, kind).expect("channelizer");
            for &(d, m) in &dials[..n] {
                rx.add_channel(d, m).expect("channel");
            }
            let mut out = Vec::new();
            let t = Instant::now();
            for _ in 0..secs as usize {
                rx.push_cf32(&block, &mut out);
                out.clear();
            }
            let cpu = t.elapsed().as_secs_f64();
            println!(
                "IQ    {kn:<6} {n:>2} channels at {} MS/s: {:>6.2} % of a core ({:>5.2} % a channel)",
                RATE as f64 / 1e6,
                100.0 * cpu / secs,
                100.0 * cpu / secs / n as f64
            );
        }
    }
}


// ---------- ShellSDR's channels, then mfsk-core's slots ----------

/// The channel ShellSDR cuts for a dial: audio 0..3200 Hz around its middle.
const CHAN_MID_HZ: f64 = 1600.0;
const CHAN_CUTOFF_HZ: f64 = 1600.0;
/// mfsk-core's front end may not have DC in the dial's 0..6 kHz window: the
/// channel is moved so that its DC sits this far below the dial.
const DC_BELOW_DIAL_HZ: f64 = 1000.0;

struct Lane {
    rx: IqReceiver,
    /// e^{j 2 pi (mid + below) / rate}, and the running phasor.
    step: Complex32,
    ph: Complex32,
    buf: Vec<f32>,
}

/// The prototype of `wsjt::rx`: the band channelizer, a shift per channel,
/// an `IqReceiver` per channel at the channel rate.
struct Receiver {
    chan: band::Channelizer,
    lanes: Vec<Lane>,
    outs: Vec<Vec<Complex32>>,
}

impl Receiver {
    fn new(fs: f64, center: f64, dials: &[(f64, Mode)]) -> Self {
        let offs: Vec<f64> = dials.iter().map(|(d, _)| d + CHAN_MID_HZ - center).collect();
        let chan = band::Channelizer::new(fs, &offs, CHAN_CUTOFF_HZ, 15_000.0);
        let r = chan.out_rate;
        let (ri, ppm) = mfsk_core::iq::plannable_rate(r).expect("a plannable channel rate");
        let lanes = dials
            .iter()
            .map(|&(d, m)| {
                let stream = IqStream::new(ri, d - DC_BELOW_DIAL_HZ, IqSampleFormat::Cf32);
                let mut rx = IqReceiver::new(stream);
                rx.set_rate_offset_ppm(ppm);
                rx.add_channel(d, m).expect("channel");
                let w = std::f64::consts::TAU * (CHAN_MID_HZ + DC_BELOW_DIAL_HZ) / r;
                Lane { rx, step: Complex32::from_polar(1.0, w as f32), ph: Complex32::new(1.0, 0.0), buf: Vec::new() }
            })
            .collect();
        Self { outs: vec![Vec::new(); dials.len()], chan, lanes }
    }

    fn push(&mut self, iq: &[Complex32], slots: &mut Vec<CompletedSlot>) {
        for o in &mut self.outs {
            o.clear();
        }
        self.chan.process(iq, &mut self.outs);
        for (lane, o) in self.lanes.iter_mut().zip(&self.outs) {
            lane.buf.clear();
            for &x in o {
                let y = x * lane.ph;
                lane.ph *= lane.step;
                lane.buf.push(y.re);
                lane.buf.push(y.im);
            }
            lane.ph /= lane.ph.norm();
            lane.rx.push_cf32(&lane.buf, slots);
        }
    }
}

const CHAN_FS: f64 = 2_000_000.0;
const CHAN_CENTER: f64 = 14_250_000.0;

fn chan_dials(n: usize) -> Vec<(f64, Mode)> {
    let mut v = vec![(14_074_000.0, Mode::Ft8), (14_080_000.0, Mode::Ft4), (14_095_600.0, Mode::Wspr)];
    let mut f = 13_500_000.0;
    while v.len() < n {
        v.push((f, Mode::Ft8));
        f += 100_000.0;
    }
    v.truncate(n);
    v
}

/// The cost on a band of noise: the channelizer and the slot cutting, no decoding.
fn run_chan() {
    let secs = 10usize;
    let mut r = Rng(51);
    let block: Vec<Complex32> = (0..CHAN_FS as usize)
        .map(|_| Complex32::new(r.gauss() as f32, r.gauss() as f32) * 0.01)
        .collect();
    for n in [1usize, 3, 6, 12] {
        let mut rx = Receiver::new(CHAN_FS, CHAN_CENTER, &chan_dials(n));
        let mut slots = Vec::new();
        let t = Instant::now();
        for _ in 0..secs {
            for b in block.chunks(20_000) {
                rx.push(b, &mut slots);
            }
            slots.clear();
        }
        let cpu = t.elapsed().as_secs_f64() / secs as f64;
        println!(
            "CHAN  {n:>2} channels at {} MS/s (channel rate {} Hz): {:>6.2} % of a core",
            CHAN_FS / 1e6,
            rx.chan.out_rate,
            100.0 * cpu
        );
    }
}

/// End to end: FT8 signals on 14.074 MHz in 2 MS/s IQ come out decoded.
fn run_chancheck() {
    let msgs = ft_msgs(10, 3);
    let (audio, sent) = make_slot(Mode::Ft8, &msgs, (-15.0, 0.0), (400.0, 2600.0), 0.5, (0.0, 0.6), 61);
    let slot_n = audio.len(); // 15 s at 12 kHz
    let dial = 14_074_000.0;
    let up = (CHAN_FS / FS) as usize; // 2 MS/s / 12 kHz: not whole, a hold of the nearest sample
    let total = ((2.0 * slot_n as f64 / FS + 1.0) * CHAN_FS) as usize; // two slots and a second
    let mut rx = Receiver::new(CHAN_FS, CHAN_CENTER, &[(dial, Mode::Ft8)]);
    let mut r = Rng(62);
    let w = std::f64::consts::TAU * (dial - CHAN_CENTER) / CHAN_FS;
    let mut slots = Vec::new();
    let mut block = Vec::with_capacity(20_000);
    let mut k = 0usize;
    while k < total {
        block.clear();
        for _ in 0..20_000.min(total - k) {
            // the audio of the second slot (the first is noise), carried
            // up as a real signal mixed to the dial (both sidebands)
            let t_audio = k as f64 * FS / CHAN_FS;
            let a = if t_audio as usize >= slot_n { audio[(t_audio as usize - slot_n).min(slot_n - 1)] } else { 0.0 };
            let a = a * 0.003;
            let ph = (w * k as f64) % std::f64::consts::TAU;
            let noise = Complex32::new(r.gauss() as f32, r.gauss() as f32) * 0.0005;
            block.push(Complex32::from_polar(a, ph as f32) + noise);
            k += 1;
        }
        rx.push(&block, &mut slots);
    }
    let _ = up;
    let mut dec = AnyDecoder::new(Mode::Ft8, default_params(Mode::Ft8));
    for s in &slots {
        let res = dec.decode(&s.input());
        let ok = res.rows.iter().filter(|r| sent.iter().any(|x| *x == r.decoded.text)).count();
        println!(
            "CHECK slot {} ({} samples): {} decodes, {ok} of {} sent; dt {:?}",
            s.period,
            s.audio.len(),
            res.rows.len(),
            sent.len(),
            res.rows.iter().map(|r| (r.decoded.dt_sec * 100.0).round() / 100.0).collect::<Vec<_>>()
        );
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let what = args.get(1).map(String::as_str).unwrap_or("all");
    let repeats: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(3);
    println!("mfsk-core 0.18.0, one thread, {repeats} repeats");
    if matches!(what, "all" | "ft8") {
        run_ft8(repeats);
    }
    if matches!(what, "all" | "ft4") {
        run_ft4(repeats);
    }
    if matches!(what, "all" | "wspr") {
        run_wspr(repeats.min(2));
    }
    if matches!(what, "all" | "iq") {
        run_iq();
    }
    if matches!(what, "all" | "chan") {
        run_chan();
    }
    if what == "chancheck" {
        run_chancheck();
    }
}

/// glibc 2.43 gave `log10f` a new symbol version, which the Pi's glibc 2.41
/// lacks; this one (on `logf`, glibc 2.17) lets a glibc build made on a newer
/// host run there.
#[unsafe(no_mangle)]
pub extern "C" fn log10f(x: f32) -> f32 {
    x.ln() * std::f32::consts::LOG10_E
}
