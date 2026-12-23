//! Offline RDS of an FM baseband (I/Q) WAV through the real WFM chain
//! (0.6.7-b): prints each change as it is decoded (with the time into the
//! file) and, at the end, the station's values and the block quality.
//!
//! Run:
//!   cargo run --release --example rds_dump -- IN.wav [offset_hz=0] [freq_hz]
//!
//! With `freq_hz`, the RDS log of that frequency is printed at the end as
//! the window and the recording's `.md` show it.

use std::path::Path;

use num_complex::Complex32;
use shellsdr::dsp::chain::VfoChain;
use shellsdr::source::file::IqReader;
use shellsdr::vfo::model::{AmAgcMode, DeemphMode, Mode};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 2 {
        eprintln!("usage: rds_dump IN.wav [offset_hz=0]");
        std::process::exit(2);
    }
    let offset: f64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let mut r = IqReader::open(Path::new(&a[1])).expect("open");
    let rate = f64::from(r.meta().sample_rate);
    let mut chain = VfoChain::new(rate, offset, Mode::Wfm, 150_000.0, AmAgcMode::Audio)
        .with_wfm(true, DeemphMode::Us50)
        .with_rds(true);
    let freq: Option<u64> = a.get(3).and_then(|s| s.parse().ok());
    let mut store = shellsdr::rds::log::RdsStore::new(5);
    let block = (rate / 50.0) as usize;
    let mut buf = vec![Complex32::new(0.0, 0.0); block];
    let (mut t, mut next) = (0.0f64, 0.0f64);
    let started = std::time::Instant::now();
    let t0 = shellsdr::rds::now_utc();
    loop {
        let n = r.read(&mut buf).expect("read");
        if n == 0 {
            break;
        }
        chain.process(&buf[..n]);
        t += n as f64 / rate;
        let rep = chain.rds_report().expect("rds");
        if let Some(f) = freq {
            store.apply(f, &rep);
        }
        for (at, e) in rep.events {
            println!("{:6.1} s  {e:?}", at - t0);
        }
        if t >= next {
            next += 10.0;
            let i = &rep.info;
            println!(
                "{t:6.1} s  -- sync {} quality {:.0}%",
                i.synced,
                100.0 * i.quality
            );
        }
    }
    let i = chain.rds_report().expect("rds").info;
    println!("\n{i:#?}");
    if let Some(f) = freq {
        println!("\n{}", store.markdown(f).join("\n"));
    }
    println!(
        "{t:.0} s of signal in {:.1} s",
        started.elapsed().as_secs_f64()
    );
}
