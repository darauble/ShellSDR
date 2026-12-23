//! A band's WSJT channels (spec 71.12): `dsp::band` cuts each dial's audio
//! (0 to 3200 Hz above it) out of the band at about 15 kHz, a shift puts
//! the channel's DC 1000 Hz below the dial, and an `mfsk-core`
//! `IqReceiver` per channel makes the 12 kHz USB audio and cuts it into
//! slots on UTC. The decoding is the worker's.

use mfsk_core::iq::plannable_rate;
use mfsk_core::prelude::{CompletedSlot, IqReceiver, IqSampleFormat, IqStream};
use num_complex::Complex32;

use super::dials::{AUDIO_HI_HZ, Dial};
use crate::dsp::band::Channelizer;

/// The middle of the audio a channel is cut around (Hz above the dial).
const MID_HZ: f64 = AUDIO_HI_HZ / 2.0;
/// The channel's cut-off, each side of the middle (-6 dB).
const CUTOFF_HZ: f64 = AUDIO_HI_HZ / 2.0;
/// The least channel rate: the dial's 0..6 kHz window, 1 kHz above DC,
/// must lie below half of it.
const MIN_RATE: f64 = 15_000.0;
/// `mfsk-core`'s front end refuses DC inside the dial's 0..6 kHz window:
/// each channel is moved so its DC lies this far below the dial.
const DC_BELOW_DIAL_HZ: f64 = 1000.0;
/// The longest hole in the band IQ filled with silence (s): the open slots
/// outlive a short overflow; a longer hole drops them.
pub const FILL_MAX_S: f64 = 1.0;
/// Silence is fed in blocks of this many band samples.
const FILL_BLOCK: usize = 16_384;

/// A slot of one channel, ready to decode.
#[derive(Debug, Clone)]
pub struct Slot {
    pub dial: Dial,
    pub slot: CompletedSlot,
}

struct Lane {
    dial: Dial,
    rx: IqReceiver,
    step: Complex32,
    ph: Complex32,
    /// Channel samples given to `rx` so far.
    samples: u64,
    buf: Vec<f32>,
    power: f64,
    power_n: u64,
}

/// The receiver of one band.
pub struct Receiver {
    chan: Channelizer,
    lanes: Vec<Lane>,
    outs: Vec<Vec<Complex32>>,
    fs: f64,
    /// The channelizer's delay (s): channel sample k is band time k / rate - delay.
    delay_s: f64,
    /// Band samples processed (and lost) so far.
    fed: u64,
    /// The last time reading: the UTC (s) of a band sample.
    anchor: Option<(f64, u64)>,
    out: Vec<Slot>,
}

impl Receiver {
    /// For IQ at `fs` centred at `center_hz`, decoding `dials` (each must
    /// lie inside the band, its audio clear of the center: `dials::pick`).
    pub fn new(fs: f64, center_hz: f64, dials: &[Dial]) -> Self {
        let offs: Vec<f64> = dials.iter().map(|d| d.hz + MID_HZ - center_hz).collect();
        let chan = Channelizer::with(fs, &offs, CUTOFF_HZ, MIN_RATE);
        let rate = chan.out_rate;
        let (ri, ppm) = plannable_rate(rate).unwrap_or((rate.round() as u32, 0.0));
        let w = std::f64::consts::TAU * (MID_HZ + DC_BELOW_DIAL_HZ) / rate;
        let lanes = dials
            .iter()
            .filter_map(|&dial| {
                let stream = IqStream::new(ri, dial.hz - DC_BELOW_DIAL_HZ, IqSampleFormat::Cf32);
                let mut rx = IqReceiver::new(stream);
                rx.set_rate_offset_ppm(ppm);
                match rx.add_channel(dial.hz, dial.sub.mode()) {
                    Ok(_) => Some(Lane {
                        dial,
                        rx,
                        step: Complex32::from_polar(1.0, w as f32),
                        ph: Complex32::new(1.0, 0.0),
                        samples: 0,
                        buf: Vec::new(),
                        power: 0.0,
                        power_n: 0,
                    }),
                    Err(e) => {
                        log::warn!("WSJT {}: {e}", dial.name());
                        None
                    }
                }
            })
            .collect::<Vec<_>>();
        let delay_s = (chan.fft_len() / 8) as f64 / fs;
        Self {
            outs: vec![Vec::new(); dials.len()],
            chan,
            lanes,
            fs,
            delay_s,
            fed: 0,
            anchor: None,
            out: Vec::new(),
        }
    }

    /// The channels decoded.
    pub fn dials(&self) -> Vec<Dial> {
        self.lanes.iter().map(|l| l.dial).collect()
    }

    /// The channel rate.
    pub fn channel_rate(&self) -> f64 {
        self.chan.out_rate
    }

    /// The UTC (s) of band sample 0: slots are cut on the UTC grid from
    /// then on (without a time they run from sample 0, right for a test).
    pub fn set_utc0(&mut self, utc0: f64) {
        self.anchor = Some((utc0, 0));
    }

    /// A reading of the clock: the next band sample is at `utc` (s). Give
    /// one as often as there is one (the engine: every block); `mfsk-core`
    /// follows the readings at a bounded rate (jitter moves the grid by
    /// milliseconds) and steps when they jump (a seek, a clock set).
    pub fn set_time(&mut self, utc: f64) {
        self.anchor = Some((utc, self.fed));
    }

    /// Feed band IQ; finished slots come out of [`Receiver::take`].
    pub fn process(&mut self, iq: &[Complex32]) {
        for o in &mut self.outs {
            o.clear();
        }
        self.chan.process(iq, &mut self.outs);
        let rate = self.chan.out_rate;
        self.fed += iq.len() as u64;
        for (lane, o) in self.lanes.iter_mut().zip(&self.outs) {
            // channel sample k is band time k / rate - delay
            if let Some((utc, at)) = self.anchor {
                let t = utc + lane.samples as f64 / rate - self.delay_s - at as f64 / self.fs;
                lane.rx.set_time((t * 1e9).round() as i64, lane.samples);
            }
            lane.buf.clear();
            for &x in o {
                lane.power += f64::from(x.norm_sqr());
                let y = x * lane.ph;
                lane.ph *= lane.step;
                lane.buf.push(y.re);
                lane.buf.push(y.im);
            }
            lane.power_n += o.len() as u64;
            lane.ph /= lane.ph.norm();
            lane.samples += o.len() as u64;
            let mut slots = Vec::new();
            lane.rx.push_cf32(&lane.buf, &mut slots);
            self.out.extend(slots.into_iter().map(|slot| Slot {
                dial: lane.dial,
                slot,
            }));
        }
    }

    /// `lost` band samples are missing before the next block: the open
    /// slots are dropped (audio across a hole is no slot).
    pub fn gap(&mut self, lost: u64) {
        let rate = self.chan.out_rate;
        self.fed += lost;
        for lane in &mut self.lanes {
            let n = (lost as f64 * rate / self.fs).round() as u64;
            lane.samples += n;
            lane.rx.gap(n);
        }
    }

    /// Samples were lost before the next block, which starts at `utc` (s):
    /// the hole is the reading less the time the samples counted since the
    /// last one give. One of up to [`FILL_MAX_S`] is filled with silence
    /// and the open slots kept (the decoders bear a moment of it); a longer
    /// one, a reading far behind (a seek back) or no reading drops them.
    /// Whether it was filled.
    pub fn gap_at(&mut self, utc: f64) -> bool {
        let Some((u, at)) = self.anchor else {
            self.gap(0);
            return false;
        };
        let lost_s = utc - (u + (self.fed - at) as f64 / self.fs);
        if !(-FILL_MAX_S..=FILL_MAX_S).contains(&lost_s) {
            self.gap(0);
            return false;
        }
        // a reading jittered behind the count: nothing to fill
        let mut n = (lost_s.max(0.0) * self.fs).round() as usize;
        let zeros = vec![Complex32::new(0.0, 0.0); n.min(FILL_BLOCK)];
        while n > 0 {
            let k = n.min(FILL_BLOCK);
            self.process(&zeros[..k]);
            n -= k;
        }
        true
    }

    /// Each channel's level since the last call (dBFS), by channel.
    pub fn levels(&mut self) -> Vec<(Dial, f32)> {
        self.lanes
            .iter_mut()
            .map(|l| {
                let p = if l.power_n > 0 {
                    l.power / l.power_n as f64
                } else {
                    0.0
                };
                l.power = 0.0;
                l.power_n = 0;
                (l.dial, (10.0 * p.max(1e-12).log10()) as f32)
            })
            .collect()
    }

    /// The slots finished since the last call.
    pub fn take(&mut self) -> Vec<Slot> {
        std::mem::take(&mut self.out)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::wsjt::Sub;
    use mfsk_core::prelude::{TxAudio, encode};

    /// Unit-variance noise, a little xorshift.
    pub struct Noise(pub u64);
    impl Noise {
        fn unit(&mut self) -> f64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
        }
        pub fn gauss(&mut self) -> f32 {
            let (u, v) = (self.unit(), self.unit());
            ((-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()) as f32
        }
    }

    /// 12 kHz audio of `n` samples with `msgs` (text, tone Hz, start s).
    pub fn audio(sub: Sub, n: usize, msgs: &[(&str, f32, f64)], amp: f32) -> Vec<f32> {
        let mut a = vec![0.0f32; n];
        for &(text, f0, start) in msgs {
            let frame = if sub == Sub::Msk144 {
                // MSK144 sits at 1500 Hz and fills the slot: `CALL1 CALL2 REPORT`
                let w: Vec<&str> = text.split_whitespace().collect();
                let _ = f0;
                mfsk_core::msk144::tx::synthesize_standard(w[0], w[1], w[2], 15, amp)
                    .expect("encodable")
            } else {
                let tx = encode(sub.mode(), text).expect("encodable");
                tx.synthesize(&TxAudio::new(12_000, f0).amplitude(amp))
            };
            let s0 = (start * 12_000.0) as usize;
            for (k, x) in frame.iter().enumerate() {
                if let Some(y) = a.get_mut(s0 + k) {
                    *y += x;
                }
            }
        }
        a
    }

    /// Band IQ at `fs` (a multiple of 12 kHz) centred at `center`: each
    /// (dial, audio) carried up as a real signal mixed to its dial, in noise.
    pub fn band(
        fs: f64,
        center: f64,
        sigs: &[(f64, &[f32])],
        noise: f32,
        seed: u64,
    ) -> Vec<Complex32> {
        let up = (fs / 12_000.0) as usize;
        let n = sigs.iter().map(|(_, a)| a.len()).max().unwrap_or(0) * up;
        let mut r = Noise(seed);
        let mut iq: Vec<Complex32> = (0..n)
            .map(|_| Complex32::new(r.gauss(), r.gauss()) * noise)
            .collect();
        for &(dial, a) in sigs {
            let w = std::f64::consts::TAU * (dial - center) / fs;
            for (k, z) in iq.iter_mut().enumerate() {
                let x = a.get(k / up).copied().unwrap_or(0.0);
                if x != 0.0 {
                    let ph = (w * k as f64) % std::f64::consts::TAU;
                    *z += Complex32::from_polar(x, ph as f32);
                }
            }
        }
        iq
    }

    #[test]
    fn the_later_modes_get_slots_of_their_periods() {
        // 31 s: MSK144 (FT8's 15 s slots) twice, Q65-30A once, JT9 (60 s) not yet
        let fs = 48_000.0;
        let center = 50_250_000.0;
        let dials = [
            Dial::new(50_260_000.0, Sub::Msk144),
            Dial::new(50_275_000.0, Sub::Q65a30),
            Dial::new(50_312_000.0, Sub::Jt9),
        ];
        let mut rx = Receiver::new(fs, center, &dials);
        assert_eq!(rx.dials(), dials);
        let silence = vec![0.0f32; 31 * 12_000];
        let iq = band(fs, center, &[(dials[0].hz, &silence)], 0.01, 3);
        for b in iq.chunks(4800) {
            rx.process(b);
        }
        let slots = rx.take();
        let n = |s: Sub| slots.iter().filter(|x| x.dial.sub == s).count();
        assert_eq!((n(Sub::Msk144), n(Sub::Q65a30), n(Sub::Jt9)), (2, 1, 0));
        assert!(slots.iter().all(|s| s.slot.is_whole()));
    }

    #[test]
    fn channels_come_out_as_slots_of_their_modes() {
        let fs = 48_000.0;
        let center = 14_070_000.0;
        let dials = [
            Dial::new(14_074_000.0, Sub::Ft8),
            Dial::new(14_080_000.0, Sub::Ft4),
        ];
        let mut rx = Receiver::new(fs, center, &dials);
        assert_eq!(rx.dials(), dials);
        assert!(rx.channel_rate() >= MIN_RATE);
        let silence = vec![0.0f32; 16 * 12_000];
        let iq = band(fs, center, &[(dials[0].hz, &silence)], 0.01, 1);
        for b in iq.chunks(4800) {
            rx.process(b);
        }
        let slots = rx.take();
        let ft8 = slots.iter().filter(|s| s.dial.sub == Sub::Ft8).count();
        let ft4 = slots.iter().filter(|s| s.dial.sub == Sub::Ft4).count();
        assert_eq!((ft8, ft4), (1, 2), "16 s: one FT8 slot, two FT4 slots");
        assert!(slots.iter().all(|s| s.slot.is_whole()));
        assert_eq!(slots[0].slot.dial_hz, slots[0].dial.hz);
    }

    #[test]
    fn readings_every_block_keep_the_grid_and_a_seek_moves_it() {
        let fs = 48_000.0;
        let dials = [Dial::new(14_074_000.0, Sub::Ft8)];
        let mut rx = Receiver::new(fs, 14_070_000.0, &dials);
        let iq = band(
            fs,
            14_070_000.0,
            &[(dials[0].hz, &vec![0.0; 60 * 12_000])],
            0.01,
            4,
        );
        let mut noise = Noise(9);
        let mut utc = |k: usize| {
            // the engine's reading: the wall clock less the block, jittery;
            // 30 s in the file is sought 10 min ahead
            let seek = if k >= 30 * 48_000 { 600.0 } else { 0.0 };
            1_800_000_007.0 + k as f64 / fs + seek + 0.02 * f64::from(noise.gauss())
        };
        for (i, c) in iq.chunks(4800).enumerate() {
            let k = i * 4800;
            if k == 30 * 48_000 {
                rx.gap(0);
            }
            rx.set_time(utc(k));
            rx.process(c);
        }
        let whole: Vec<i64> = rx
            .take()
            .iter()
            .filter(|s| s.slot.is_whole())
            .map(|s| {
                s.slot
                    .utc_ns
                    .expect("on the clock")
                    .div_euclid(1_000_000_000)
            })
            .collect();
        assert_eq!(whole, [1_800_000_015, 1_800_000_645]);
    }

    #[test]
    fn a_gap_drops_the_open_slot() {
        let fs = 48_000.0;
        let dials = [Dial::new(14_074_000.0, Sub::Ft8)];
        let mut rx = Receiver::new(fs, 14_070_000.0, &dials);
        let iq = band(
            fs,
            14_070_000.0,
            &[(dials[0].hz, &vec![0.0; 16 * 12_000])],
            0.01,
            2,
        );
        let (a, b) = iq.split_at(10 * 48_000);
        for c in a.chunks(4800) {
            rx.process(c);
        }
        rx.gap(48_000);
        for c in b.chunks(4800) {
            rx.process(c);
        }
        assert!(
            rx.take().is_empty(),
            "the slot across the hole is not a slot"
        );
    }

    /// FT8 band IQ with `hole_s` lost 10 s in, fed with the engine's
    /// jittery readings and `gap_at` after the hole: the whole slots' UTC.
    fn slots_across_a_hole(hole_s: f64) -> Vec<i64> {
        let fs = 48_000.0;
        let dials = [Dial::new(14_074_000.0, Sub::Ft8)];
        let mut rx = Receiver::new(fs, 14_070_000.0, &dials);
        let iq = band(
            fs,
            14_070_000.0,
            &[(dials[0].hz, &vec![0.0; 24 * 12_000])],
            0.01,
            5,
        );
        let hole = (hole_s * fs) as usize;
        let mut noise = Noise(11);
        for (i, c) in iq.chunks(4800).enumerate() {
            let k = i * 4800;
            if (10 * 48_000..10 * 48_000 + hole).contains(&k) {
                continue;
            }
            let utc = 1_800_000_000.0 + k as f64 / fs + 0.02 * f64::from(noise.gauss());
            if k == 10 * 48_000 + hole {
                rx.gap_at(utc);
            }
            rx.set_time(utc);
            rx.process(c);
        }
        rx.take()
            .iter()
            .filter(|s| s.slot.is_whole())
            .map(|s| {
                s.slot
                    .utc_ns
                    .expect("on the clock")
                    .div_euclid(1_000_000_000)
            })
            .collect()
    }

    #[test]
    fn a_short_hole_is_filled_and_a_long_one_drops_the_slot() {
        assert_eq!(slots_across_a_hole(0.3), [1_800_000_000], "filled");
        assert_eq!(slots_across_a_hole(2.0), Vec::<i64>::new(), "dropped");
    }

    #[test]
    fn slots_follow_the_utc_grid() {
        let fs = 48_000.0;
        let dials = [Dial::new(14_074_000.0, Sub::Ft8)];
        let mut rx = Receiver::new(fs, 14_070_000.0, &dials);
        // band sample 0 is 7 s past a slot boundary: the first whole slot
        // ends 23 s in
        rx.set_utc0(1_800_000_007.0);
        let iq = band(
            fs,
            14_070_000.0,
            &[(dials[0].hz, &vec![0.0; 24 * 12_000])],
            0.01,
            3,
        );
        for c in iq.chunks(4800) {
            rx.process(c);
        }
        let slots = rx.take();
        let whole: Vec<_> = slots.iter().filter(|s| s.slot.is_whole()).collect();
        assert_eq!(
            whole.len(),
            1,
            "{:?}",
            slots.iter().map(|s| s.slot.period).collect::<Vec<_>>()
        );
        let utc = whole[0].slot.utc_ns.expect("on the clock") / 1_000_000_000;
        assert_eq!(utc % 15, 0, "starts on a boundary");
        assert_eq!(utc, 1_800_000_015);
    }
}
