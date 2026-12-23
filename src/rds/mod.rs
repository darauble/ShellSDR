//! RDS, the Radio Data System of FM broadcasting (0.6.7-b, SPECIFICATION
//! 65): demodulation from the multiplex signal ([`demod`]), blocks and
//! groups ([`blocks`]), what the station says ([`decoder`]), its character
//! set ([`charset`]).

pub mod blocks;
pub mod charset;
pub mod day;
pub mod decoder;
pub mod demod;
#[cfg(test)]
pub mod encoder;
pub mod log;
pub mod scan;

pub use decoder::{PTY_ALARM, RdsDecoder, RdsEvent, RdsInfo, pty_name};

/// The wall clock, UTC seconds.
pub fn now_utc() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// What the receiver hands on about twice a second: the current values and
/// the changes since the last report (each with its UTC time).
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RdsReport {
    pub info: RdsInfo,
    pub events: Vec<(f64, RdsEvent)>,
    /// The audio is stereo (the pilot is locked).
    #[serde(default)]
    pub stereo: bool,
    /// The frequency it was decoded at (Hz; 0: not known, the VFO's).
    #[serde(default)]
    pub freq_hz: u64,
}

/// The whole receiver: multiplex signal in, reports out.
pub struct RdsReceiver {
    demod: demod::RdsDemod,
    sync: blocks::BlockSync,
    dec: RdsDecoder,
    /// Block counts at the last quality update.
    last: blocks::BlockStats,
    /// Bits since then.
    bits: u64,
}

/// Bits between quality updates (about 4 s).
const QUALITY_BITS: u64 = 4_750;

impl RdsReceiver {
    pub fn new(if_rate: f64) -> Self {
        Self {
            demod: demod::RdsDemod::new(if_rate),
            sync: blocks::BlockSync::new(),
            dec: RdsDecoder::new(),
            last: blocks::BlockStats::default(),
            bits: 0,
        }
    }

    /// Feed the multiplex signal received at `t` (UTC seconds).
    pub fn process(&mut self, mpx: &[f32], t: f64) {
        for bit in self.demod.process(mpx) {
            if let Some(g) = self.sync.push(bit) {
                self.dec.group(&g, t);
            }
            self.bits += 1;
            if self.bits >= QUALITY_BITS {
                self.bits = 0;
                let s = self.sync.stats;
                let ok = (s.good + s.mended) - (self.last.good + self.last.mended);
                let all = ok + (s.bad - self.last.bad);
                // blocks expected in the period: bits / 26
                let q = ok as f32 / (QUALITY_BITS as f32 / 26.0).max(all as f32);
                self.last = s;
                self.dec
                    .set_reception(self.sync.synced(), q.clamp(0.0, 1.0));
            }
        }
        if !self.sync.synced() && self.dec.info().synced {
            self.dec.set_reception(false, self.dec.info().quality);
        }
    }

    /// What the station says now.
    pub fn info(&self) -> &RdsInfo {
        self.dec.info()
    }

    /// The current values and the changes since the last call.
    pub fn report(&mut self) -> RdsReport {
        RdsReport {
            info: self.dec.info().clone(),
            events: self.dec.take_events(),
            stereo: false,
            freq_hz: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::encoder::{TxGroup, ps_groups, rt_groups, rt_plus_groups};
    use super::*;

    const PI: u16 = 0x5201;

    fn station() -> Vec<TxGroup> {
        let rt = "Now: Foje - Laikas";
        let mut g = ps_groups(PI, 10, "LRT ŠIAU", (75, 100));
        g.extend(rt_groups(PI, 10, rt, false));
        g.extend(ps_groups(PI, 10, "LRT ŠIAU", (75, 100)));
        // title "Laikas" at 12, artist "Foje" at 5
        g.extend(rt_plus_groups(PI, 10, (12, 6), (5, 4)));
        g
    }

    /// The whole receiver: synthetic FM multiplex (music, pilot, RDS) at
    /// the WFM IF rate.
    fn receive(rate: f64, secs: f64, level: f64, noise: f32) -> RdsReport {
        let mut mpx = crate::dsp::stereo::tests::mpx(
            rate,
            secs,
            true,
            |t| (std::f64::consts::TAU * 1_000.0 * t).sin(),
            |t| 0.5 * (std::f64::consts::TAU * 400.0 * t).sin(),
        );
        let rds = encoder::rds_signal(rate, secs, &station(), level);
        let mut seed = 12345u32;
        for (m, r) in mpx.iter_mut().zip(rds) {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let n = (seed >> 8) as f32 / (1 << 24) as f32 - 0.5;
            *m += r + noise * n;
        }
        let mut rx = RdsReceiver::new(rate);
        let mut report = RdsReport::default();
        for (k, chunk) in mpx.chunks(4096).enumerate() {
            rx.process(chunk, 1_000.0 + k as f64 * 4096.0 / rate);
            let r = rx.report();
            report.info = r.info;
            report.events.extend(r.events);
        }
        report
    }

    #[test]
    fn a_station_reads_out_of_the_multiplex() {
        let r = receive(250_000.0, 14.0, 0.04, 0.0);
        let i = &r.info;
        assert_eq!(i.pi, Some(PI), "{i:?}");
        assert_eq!(i.ps, "LRT ŠIAU");
        assert_eq!(i.pty, 10);
        assert_eq!(pty_name(i.pty), "Pop Music");
        assert_eq!(i.rt, "Now: Foje - Laikas", "{:?}", r.events);
        assert_eq!(i.song, Some(("Foje".into(), "Laikas".into())));
        assert_eq!(i.af, vec![95_000, 97_500]);
        assert!(i.synced && i.quality > 0.95, "{i:?}");
        assert!(matches!(r.events[0].1, RdsEvent::Pi(PI)), "{:?}", r.events);
        let songs = r
            .events
            .iter()
            .filter(|e| matches!(e.1, RdsEvent::Song { .. }));
        assert_eq!(songs.count(), 1, "a repeated song is told once");
    }

    #[test]
    fn a_weak_noisy_signal_still_reads_at_another_if_rate() {
        let r = receive(240_000.0, 10.0, 0.02, 0.3);
        assert_eq!(r.info.pi, Some(PI), "{:?}", r.info);
        assert_eq!(r.info.ps, "LRT ŠIAU", "{:?} {:?}", r.info, r.events);
    }
}
