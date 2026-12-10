//! Decode the 2G ALE calls of an IQ baseband WAV (spec 60.9-5) with the
//! ALE VFO type's processor, as the engine runs it: the VFO on the file's
//! centre, the channels of the built-in lists (or those given) inside the
//! span.
//!
//! `cargo run --release --example ale_iq -- in.wav [span_khz] [channels]`
//! `channels` as the settings keep them (`14109.0,4632.0l`).

use num_complex::Complex32;
use shellsdr::source::file::IqReader;
use shellsdr::vfo::types::{DataItem, Settings, usable};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let path = a.first().expect("an IQ WAV");
    let span: f64 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(240.0);
    let mut r = IqReader::open(std::path::Path::new(path)).expect("open");
    let rate = r.meta().sample_rate as f64;
    let center = r.meta().center_hz.expect("the centre in the file name") as f64;
    let channels = a.get(2).cloned().unwrap_or_else(|| {
        let mut all = Vec::new();
        for (_, text) in shellsdr::ale::SEED {
            let n: shellsdr::ale::lists::Network = serde_json::from_str(text).expect("seed");
            all.extend(n.channels.iter().map(|c| shellsdr::ale::rx::Channel {
                khz: c.khz,
                lsb: false,
            }));
        }
        shellsdr::ale::rx::format_channels(&all)
    });
    let mut s = Settings::new();
    s.insert("span_khz".into(), span.into());
    s.insert("channels".into(), channels.into());
    s.insert("_vfo_hz".into(), center.into());
    s.insert("_center_hz".into(), center.into());
    let mut p = usable("ALE")
        .expect("the ALE type")
        .build_processor(&s, rate, 0.0);
    let mut buf = vec![Complex32::new(0.0, 0.0); 65_536];
    let mut fed = 0u64;
    let t = std::time::Instant::now();
    let mut first = true;
    loop {
        let n = r.read(&mut buf).expect("read");
        if n == 0 {
            p.finish();
        } else {
            p.process(&buf[..n]);
            fed += n as u64;
        }
        for item in p.take_data() {
            match item {
                DataItem::AleCall(c) => println!(
                    "{:8.1} s  {:9.1} kHz  {:5} from {:10} to {:?}  AMD {:?}  words {} lost {} corrected {}  SNR {:.1} dB",
                    fed as f64 / rate - c.age_s,
                    c.channel.khz,
                    c.call.kind.name(),
                    c.call.from,
                    c.call.to,
                    c.call.amd,
                    c.call.received,
                    c.call.lost,
                    c.call.corrected,
                    c.call.snr_db
                ),
                DataItem::AleStatus { channels } if first => {
                    first = false;
                    println!(
                        "channels: {}",
                        channels
                            .iter()
                            .map(|c| format!("{:.1}", c.channel.khz))
                            .collect::<Vec<_>>()
                            .join(" ")
                    );
                }
                _ => {}
            }
        }
        if n == 0 {
            break;
        }
    }
    let audio = fed as f64 / rate;
    println!(
        "{audio:.0} s of IQ in {:.1} s: {:.1} % of one core",
        t.elapsed().as_secs_f64(),
        100.0 * t.elapsed().as_secs_f64() / audio
    );
}
