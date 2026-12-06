//! Measure the DSP work of one to four VFOs on synthetic IQ (spec 37.10),
//! as a fraction of real time: the source decimation and the FFT once, then
//! a channel processor per VFO, as the engine runs them (each VFO's
//! channelizer at the full effective rate plus its decoder). Above ~100%
//! the live engine cannot keep up and the driver drops IQ blocks.
//!
//! `cargo run --release --example vfo_load -- [sample_rate] [decimation] [types]`
//!
//! `types` is a comma list of VFO types in panel order (default
//! `Voice,DSC,HFDL,FAX`, the 1.0 budget's set); every prefix of it is
//! measured, so one run prints one to four VFOs.

use num_complex::Complex32;
use shellsdr::dsp::fft::SpectrumAnalyzer;
use shellsdr::dsp::power_decimator::PowerDecimator;
use shellsdr::engine::{FFT_AVG_ALPHA, FFT_FPS, FFT_SIZE};
use shellsdr::vfo::types::{Settings, VfoProcessor, usable};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let sr: f64 = a
        .first()
        .and_then(|s| s.parse().ok())
        .unwrap_or(2_000_000.0);
    let dec: u32 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(1);
    let types: Vec<String> = a
        .get(2)
        .map_or("Voice,DSC,HFDL,FAX", String::as_str)
        .split(',')
        .map(str::to_string)
        .collect();
    let block = 65_536usize; // a typical SoapySDR MTU-sized read
    let secs = 5.0;
    let n_blocks = (sr * secs / block as f64) as usize;
    let mut ph = 0.0f32;
    let iq: Vec<Complex32> = (0..block)
        .map(|_| {
            ph += 0.0123;
            Complex32::new(ph.cos() * 0.05 + 0.001, ph.sin() * 0.05)
        })
        .collect();
    let center = 8_500_000.0;
    for n in 1..=types.len() {
        let mut d = PowerDecimator::new(dec);
        let eff = sr / d.ratio() as f64;
        let mut fft = SpectrumAnalyzer::new(FFT_SIZE, eff, FFT_FPS, FFT_AVG_ALPHA);
        let mut chains: Vec<(String, Box<dyn VfoProcessor>)> = types[..n]
            .iter()
            .enumerate()
            .filter_map(|(i, id)| {
                let t = usable(id)?;
                let offset = (i as f64 - 1.5) * eff * 0.2;
                let mut s: Settings = t.defaults();
                s.insert("_vfo_hz".into(), (center + offset).into());
                s.insert("_center_hz".into(), center.into());
                Some((id.clone(), t.build_processor(&s, eff, offset)))
            })
            .collect();
        let mut out = Vec::new();
        let (mut t_front, mut t_vfo) = (0.0, vec![0.0; chains.len()]);
        for _ in 0..n_blocks {
            let t = std::time::Instant::now();
            d.process(&iq, &mut out);
            let _ = fft.feed(&out);
            t_front += t.elapsed().as_secs_f64();
            for (k, (_, c)) in chains.iter_mut().enumerate() {
                let t = std::time::Instant::now();
                let _ = c.process(&out);
                let _ = c.take_data();
                t_vfo[k] += t.elapsed().as_secs_f64();
            }
        }
        let p = |t: f64| 100.0 * t / secs;
        let each: Vec<String> = chains
            .iter()
            .zip(&t_vfo)
            .map(|((id, _), t)| format!("{id} {:.1}%", p(*t)))
            .collect();
        let total = t_front + t_vfo.iter().sum::<f64>();
        println!(
            "{sr} Hz /{dec}, {n} VFO: front {:.1}%  {}  total {:.1}% of real time",
            p(t_front),
            each.join("  "),
            p(total)
        );
    }
}
