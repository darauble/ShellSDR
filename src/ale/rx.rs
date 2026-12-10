//! The band receiver of the ALE VFO type (spec 60.3, step 60.9-5): every
//! chosen channel of the band at once. The band is split by the shared
//! channelizer (`crate::dsp::band`), each channel taken to 8 kHz and given to
//! its own [`Modem`] and [`Calls`].
//!
//! A channel is its dial frequency and sideband, as the lists give it. Its
//! tones lie 750 to 2500 Hz above the dial (USB) or below it (LSB), so the
//! channelizer is centred 1625 Hz off the dial; an LSB channel is the
//! conjugate, which mirrors it into the USB order.

use num_complex::Complex32;
use serde::{Deserialize, Serialize};

use super::call::{Call, Calls, Kind};
use super::modem::{Modem, RATE, Thresholds};
use crate::dsp::band::Channelizer;

/// The most channels a VFO decodes (spec 60.3, fixed from the Pi 3's 0.58 %
/// of a core per channel in step 2).
pub const MAX_CHANNELS: usize = 64;

/// The middle of the tones above the dial (Hz).
const TONES_MID_HZ: f64 = 1625.0;
/// A channel's tones reach this far from their middle, with room for a
/// mistuned station (Hz).
const HALF_WIDTH_HZ: f64 = 1000.0;
/// Seconds of signal between two status items.
pub const STATUS_EVERY_S: f64 = 0.5;

/// A channel: the dial (kHz) and the sideband.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Channel {
    pub khz: f64,
    #[serde(default)]
    pub lsb: bool,
}

impl Channel {
    /// The centre of its tones (Hz).
    pub fn tones_hz(&self) -> f64 {
        self.khz * 1000.0
            + if self.lsb {
                -TONES_MID_HZ
            } else {
                TONES_MID_HZ
            }
    }
}

/// The channels as the VFO's settings keep them: `9106.0,4632.0l`.
pub fn format_channels(ch: &[Channel]) -> String {
    ch.iter()
        .map(|c| format!("{:.1}{}", c.khz, if c.lsb { "l" } else { "" }))
        .collect::<Vec<_>>()
        .join(",")
}

/// The channels read back from [`format_channels`]; bad items are skipped.
pub fn parse_channels(s: &str) -> Vec<Channel> {
    s.split(',')
        .filter_map(|p| {
            let p = p.trim();
            let (num, lsb) = match p.strip_suffix('l') {
                Some(n) => (n, true),
                None => (p.strip_suffix('u').unwrap_or(p), false),
            };
            let khz: f64 = num.parse().ok()?;
            (khz.is_finite() && khz > 0.0).then_some(Channel { khz, lsb })
        })
        .collect()
}

/// The channels a VFO at `vfo_hz` with `span_khz` decodes from IQ centred at
/// `center_hz` at `rate`: those whose tones lie inside the span and inside 90
/// % of the band, the nearest to the VFO first, at most [`MAX_CHANNELS`];
/// returned in frequency order with how many there were in all.
pub fn pick(
    all: &[Channel],
    vfo_hz: f64,
    span_khz: f64,
    center_hz: f64,
    rate: f64,
) -> (Vec<Channel>, usize) {
    let half_span = span_khz * 500.0;
    let half_band = 0.45 * rate;
    let mut inside: Vec<Channel> = all
        .iter()
        .copied()
        .filter(|c| {
            let t = c.tones_hz();
            let (lo, hi) = (t - HALF_WIDTH_HZ, t + HALF_WIDTH_HZ);
            lo >= vfo_hz - half_span
                && hi <= vfo_hz + half_span
                && lo >= center_hz - half_band
                && hi <= center_hz + half_band
        })
        .collect();
    inside.sort_by(|a, b| a.khz.total_cmp(&b.khz).then(a.lsb.cmp(&b.lsb)));
    inside.dedup();
    let total = inside.len();
    if total > MAX_CHANNELS {
        inside.sort_by(|a, b| {
            (a.tones_hz() - vfo_hz)
                .abs()
                .total_cmp(&(b.tones_hz() - vfo_hz).abs())
        });
        inside.truncate(MAX_CHANNELS);
        inside.sort_by(|a, b| a.khz.total_cmp(&b.khz));
    }
    (inside, total)
}

/// A call heard, with its channel and how long ago it started (seconds of
/// signal before the end of the samples processed).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RxCall {
    pub channel: Channel,
    pub age_s: f64,
    pub call: Call,
}

/// A channel's state now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChannelStatus {
    pub channel: Channel,
    /// The kind of the frame being heard (as far as it goes), None: idle.
    pub busy: Option<Kind>,
    /// The channel's power (dBFS, mean over the last status period).
    pub level_db: f32,
}

/// Takes a channel from the channelizer's rate to 8 kHz (linear, enough
/// for a channel low-passed to well inside both rates).
struct Linear {
    step: f64,
    pos: f64,
    prev: Complex32,
}

impl Linear {
    fn new(in_rate: f64) -> Self {
        Self {
            step: in_rate / RATE,
            pos: 0.0,
            prev: Complex32::new(0.0, 0.0),
        }
    }

    fn process(&mut self, x: &[Complex32], out: &mut Vec<Complex32>) {
        // `pos` is where the next output falls, counted from `prev` (index
        // -1 of `x`).
        for (i, &s) in x.iter().enumerate() {
            let at = i as f64;
            while self.pos <= at + 1.0 - 1e-12 {
                let f = (self.pos - at) as f32;
                let a = if i == 0 { self.prev } else { x[i - 1] };
                out.push(a + (s - a) * f);
                self.pos += self.step;
            }
            if i + 1 == x.len() {
                self.prev = s;
            }
        }
        self.pos -= x.len() as f64;
    }
}

struct Lane {
    channel: Channel,
    to8k: Linear,
    modem: Modem,
    calls: Calls,
    buf: Vec<Complex32>,
    power: f64,
    power_n: u64,
}

/// The receiver of a band.
pub struct Receiver {
    chan: Channelizer,
    lanes: Vec<Lane>,
    bufs: Vec<Vec<Complex32>>,
    /// The channelizer's delay (s), taken off the calls' age.
    delay_s: f64,
    fs: f64,
    fed: u64,
    next_status: u64,
    out: Vec<RxCall>,
    level: Vec<f32>,
}

impl Receiver {
    /// For IQ at `fs` centred at `center_hz`, decoding `channels`.
    pub fn new(fs: f64, center_hz: f64, channels: &[Channel]) -> Self {
        let offs: Vec<f64> = channels.iter().map(|c| c.tones_hz() - center_hz).collect();
        let chan = Channelizer::new(fs, &offs);
        let lanes = channels
            .iter()
            .map(|&channel| Lane {
                channel,
                to8k: Linear::new(chan.out_rate),
                // the tones sit at -875 .. +875 Hz around the channel's centre
                modem: Modem::with(-TONES_MID_HZ, Thresholds::default()),
                calls: Calls::new(),
                buf: Vec::new(),
                power: 0.0,
                power_n: 0,
            })
            .collect();
        let delay_s = (chan.fft_len() / 8) as f64 / fs;
        Self {
            bufs: vec![Vec::new(); channels.len()],
            chan,
            lanes,
            delay_s,
            fs,
            fed: 0,
            next_status: 0,
            out: Vec::new(),
            level: vec![-120.0; channels.len()],
        }
    }

    /// The channels decoded.
    pub fn channels(&self) -> Vec<Channel> {
        self.lanes.iter().map(|l| l.channel).collect()
    }

    /// Feed samples; the calls closed come out of [`Receiver::take`].
    pub fn process(&mut self, x: &[Complex32]) {
        for b in &mut self.bufs {
            b.clear();
        }
        self.chan.process(x, &mut self.bufs);
        self.fed += x.len() as u64;
        for (lane, b) in self.lanes.iter_mut().zip(&self.bufs) {
            lane.buf.clear();
            lane.to8k.process(b, &mut lane.buf);
            if lane.channel.lsb {
                for s in &mut lane.buf {
                    *s = s.conj();
                }
            }
            lane.power += lane
                .buf
                .iter()
                .map(|s| f64::from(s.norm_sqr()))
                .sum::<f64>();
            lane.power_n += lane.buf.len() as u64;
            lane.modem.process(&lane.buf);
            let words = lane.modem.take();
            lane.calls.push(&words);
            let now = lane.modem.samples();
            lane.calls.tick(now);
            for call in lane.calls.take() {
                let age = now.saturating_sub(call.start) as f64 / RATE + self.delay_s;
                self.out.push(RxCall {
                    channel: lane.channel,
                    age_s: age,
                    call,
                });
            }
        }
        if self.fed >= self.next_status {
            self.next_status = self.fed + (STATUS_EVERY_S * self.fs) as u64;
            for (lane, level) in self.lanes.iter_mut().zip(&mut self.level) {
                if lane.power_n > 0 {
                    let p = lane.power / lane.power_n as f64;
                    *level = (10.0 * p.max(1e-12).log10()) as f32;
                }
                lane.power = 0.0;
                lane.power_n = 0;
            }
        }
    }

    /// Each channel's state now.
    pub fn status(&self) -> Vec<ChannelStatus> {
        self.lanes
            .iter()
            .zip(&self.level)
            .map(|(l, &level_db)| ChannelStatus {
                channel: l.channel,
                busy: l.calls.busy(),
                level_db,
            })
            .collect()
    }

    /// The calls closed since the last call.
    pub fn take(&mut self) -> Vec<RxCall> {
        std::mem::take(&mut self.out)
    }

    /// The end of the input: close every frame.
    pub fn finish(&mut self) {
        for lane in &mut self.lanes {
            lane.modem.flush();
            let words = lane.modem.take();
            lane.calls.push(&words);
            lane.calls.close();
            let now = lane.modem.samples();
            for call in lane.calls.take() {
                self.out.push(RxCall {
                    channel: lane.channel,
                    age_s: now.saturating_sub(call.start) as f64 / RATE + self.delay_s,
                    call,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ale::tx::{self, Modulator};

    #[test]
    fn channels_round_trip_through_the_settings() {
        let ch = vec![
            Channel {
                khz: 9106.0,
                lsb: false,
            },
            Channel {
                khz: 4632.5,
                lsb: true,
            },
        ];
        let s = format_channels(&ch);
        assert_eq!(s, "9106.0,4632.5l");
        assert_eq!(parse_channels(&s), ch);
        assert_eq!(
            parse_channels(" 7102u, x, -3,"),
            [Channel {
                khz: 7102.0,
                lsb: false
            }]
        );
    }

    #[test]
    fn the_span_and_the_band_pick_the_channels() {
        let ch = |khz| Channel { khz, lsb: false };
        let all = [
            ch(10_000.0),
            ch(10_100.0),
            ch(10_198.0),
            ch(10_400.0),
            ch(9_900.0),
        ];
        // a 250 kHz band at 10.1 MHz, a 200 kHz span at the VFO
        let (got, total) = pick(&all, 10_100_000.0, 200.0, 10_100_000.0, 250_000.0);
        assert_eq!(got, [ch(10_000.0), ch(10_100.0)]);
        assert_eq!(total, 2);
        // 10 198 + 2.6 kHz is past the span's edge at 10 200
        let (got, _) = pick(&all, 10_100_000.0, 210.0, 10_100_000.0, 250_000.0);
        assert!(got.contains(&ch(10_198.0)), "{got:?}");
        // the limit keeps the nearest
        let many: Vec<Channel> = (0..100).map(|i| ch(10_000.0 + i as f64)).collect();
        let (got, total) = pick(&many, 10_050_000.0, 400.0, 10_050_000.0, 250_000.0);
        assert_eq!((got.len(), total), (MAX_CHANNELS, 100));
        assert!(got.iter().any(|c| c.khz == 10_048.0) && !got.iter().any(|c| c.khz == 10_000.0));
        assert!(got.windows(2).all(|w| w[0].khz < w[1].khz));
    }

    #[test]
    fn linear_resampling_keeps_a_tone() {
        let rate = 15_625.0;
        let mut r = Linear::new(rate);
        let x: Vec<Complex32> = (0..15_625)
            .map(|n| {
                Complex32::from_polar(
                    1.0,
                    (std::f64::consts::TAU * 500.0 * n as f64 / rate) as f32,
                )
            })
            .collect();
        let mut out = Vec::new();
        for c in x.chunks(777) {
            r.process(c, &mut out);
        }
        assert!((out.len() as i64 - 8000).abs() <= 1, "{}", out.len());
        // the phase steps by 500 / 8000 of a turn
        let want = std::f64::consts::TAU * 500.0 / 8000.0;
        for w in out[10..].windows(2) {
            let d = f64::from((w[1] * w[0].conj()).arg());
            assert!((d - want).abs() < 0.01, "{d}");
        }
    }

    /// A sounding on a channel of a wide band, as the VFO hears it.
    fn band_signal(fs: f64, center: f64, channel: Channel, lead_s: f64) -> Vec<Complex32> {
        let frame = tx::sounding("PLA", true, 4);
        // the audio at 48 kHz, then shifted to the channel's place in the band
        let audio = Modulator::new(48_000.0).tones(&tx::symbols(&frame));
        let lead = (lead_s * fs) as usize;
        let n = lead + (audio.len() as f64 * fs / 48_000.0) as usize + (fs * 0.6) as usize;
        let off = channel.khz * 1000.0 - center;
        let mut x = vec![Complex32::new(0.0, 0.0); n];
        // the analytic audio: a tone at f is e^{j 2 pi f t}; USB puts it
        // above the dial, LSB below
        let tone = |t: f64| -> Option<f64> {
            let i = (t * 48_000.0) as usize;
            (i < audio.len()).then(|| f64::from(audio[i]))
        };
        let syms = tx::symbols(&frame);
        let sym_s = 1.0 / tx::BAUD;
        let mut phase = 0.0f64;
        for (k, s) in x.iter_mut().enumerate().skip(lead) {
            let t = (k - lead) as f64 / fs;
            if tone(t).is_none() {
                break;
            }
            let i = ((t / sym_s) as usize).min(syms.len() - 1);
            let f = tx::TONE_HZ[syms[i] as usize];
            let sign = if channel.lsb { -1.0 } else { 1.0 };
            phase += std::f64::consts::TAU * (off + sign * f) / fs;
            *s = Complex32::from_polar(0.3, phase as f32);
        }
        // a little noise and another station's carrier
        for (k, s) in x.iter_mut().enumerate() {
            let p = std::f64::consts::TAU * (off + 30_000.0) * k as f64 / fs;
            *s += Complex32::from_polar(0.1, p as f32);
        }
        x
    }

    fn run(fs: f64, channel: Channel, others: &[Channel]) -> (Vec<RxCall>, Vec<ChannelStatus>) {
        let center = 10_000_000.0;
        let x = band_signal(fs, center, channel, 0.3);
        let mut all = vec![channel];
        all.extend_from_slice(others);
        let mut r = Receiver::new(fs, center, &all);
        let mut st = Vec::new();
        for c in x.chunks(8192) {
            r.process(c);
            if let Some(s) = r.status().into_iter().find(|s| s.busy.is_some()) {
                st.push(s);
            }
        }
        r.finish();
        (r.take(), st)
    }

    #[test]
    fn a_sounding_in_a_band_comes_out_on_its_channel() {
        for (fs, lsb) in [
            (250_000.0, false),
            (48_000.0, false),
            (250_000.0, true),
            (2_000_000.0, false),
        ] {
            let ch = Channel { khz: 10_011.0, lsb };
            let other = Channel {
                khz: 10_005.0,
                lsb: false,
            };
            let (calls, busy) = run(fs, ch, &[other]);
            assert_eq!(calls.len(), 1, "{fs} {lsb}: {calls:?}");
            let c = &calls[0];
            assert_eq!(c.channel, ch);
            assert_eq!((c.call.kind, c.call.from.as_str()), (Kind::Sound, "PLA"));
            assert_eq!(c.call.lost, 0, "{fs} {lsb}");
            assert!(
                !busy.is_empty() && busy.iter().all(|s| s.channel == ch),
                "{fs}"
            );
            assert!(busy.iter().any(|s| s.busy == Some(Kind::Sound)));
        }
    }

    #[test]
    fn no_channels_is_quiet() {
        let mut r = Receiver::new(48_000.0, 7_000_000.0, &[]);
        r.process(&vec![Complex32::new(0.1, 0.0); 48_000]);
        assert!(r.take().is_empty() && r.status().is_empty());
    }
}
