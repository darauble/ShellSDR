//! The decode worker (spec 71.5, 71.12): one for the program
//! ([`shared`]), fed the slots of every WSJT VFO. A small pool of threads (a
//! quarter of the cores: one on a Pi 3); a channel's decoder is kept between
//! slots (its call-sign table); a slot still waiting when the next of its
//! channel comes is dropped and counted, so a too-deep setting shows as
//! dropped slots instead of growing lag; the short modes go first.
//!
//! Each job carries its owner (a processor's [`new_owner`] id), who takes
//! its own results ([`Worker::take_for`]), and its depth; `Auto` is decided
//! here per mode from the time the slots take ([`AutoDepth`]).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use mfsk_core::Wspr;
use mfsk_core::decoder::default_params;
use mfsk_core::msg::WsprMessage;
use mfsk_core::prelude::{AnyDecoder, CompletedSlot, Decoder, Depth};
use serde::{Deserialize, Serialize};

use super::dials::{Dial, Sub};
use super::rx::Slot;

/// The decoding depth a VFO asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum Pref {
    /// Normal while the slots take little of their time, Fast when not.
    #[default]
    Auto,
    Fast,
    Normal,
    Deep,
}

impl Pref {
    pub const ALL: [Pref; 4] = [Pref::Auto, Pref::Fast, Pref::Normal, Pref::Deep];

    pub fn name(self) -> &'static str {
        match self {
            Pref::Auto => "Auto",
            Pref::Fast => "Fast",
            Pref::Normal => "Normal",
            Pref::Deep => "Deep",
        }
    }

    pub fn parse(s: &str) -> Option<Pref> {
        Pref::ALL
            .into_iter()
            .find(|p| p.name().eq_ignore_ascii_case(s.trim()))
    }
}

/// A slot to decode, whose and how deep.
#[derive(Debug, Clone)]
pub struct Job {
    pub owner: u64,
    pub slot: Slot,
    pub depth: Pref,
}

/// A WSPR message's fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WsprFields {
    /// 1: call, grid, power; 2: a compound call, power; 3: a call's hash,
    /// a 6-character grid, power.
    pub kind: u8,
    /// The call (type 3: as the decoder resolved the hash, empty if not).
    pub call: String,
    pub grid: String,
    pub dbm: i32,
}

impl WsprFields {
    fn of(m: &WsprMessage, text: &str) -> WsprFields {
        match m {
            WsprMessage::Type1 {
                callsign,
                grid,
                power_dbm,
            } => WsprFields {
                kind: 1,
                call: callsign.clone(),
                grid: grid.clone(),
                dbm: *power_dbm,
            },
            WsprMessage::Type2 {
                callsign,
                power_dbm,
            } => WsprFields {
                kind: 2,
                call: callsign.clone(),
                grid: String::new(),
                dbm: *power_dbm,
            },
            WsprMessage::Type3 {
                grid6, power_dbm, ..
            } => {
                // the call as resolved in the text (`<LY2BOS> KO24ab 37`)
                let first = text.split_whitespace().next().unwrap_or("");
                let c = first.trim_start_matches('<').trim_end_matches('>');
                WsprFields {
                    kind: 3,
                    call: if c == "..." {
                        String::new()
                    } else {
                        c.to_string()
                    },
                    grid: grid6.clone(),
                    dbm: *power_dbm,
                }
            }
        }
    }
}

/// One decoded message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decode {
    /// As WSJT-X prints it.
    pub text: String,
    /// Tone 0 above the dial (Hz).
    pub af_hz: f32,
    pub snr_db: f32,
    pub dt_s: f32,
    /// WSPR's drift over the frame (Hz).
    pub drift_hz: Option<f32>,
    /// WSPR's message, its fields.
    pub wspr: Option<WsprFields>,
}

/// What a slot gave.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub owner: u64,
    pub dial: Dial,
    /// The slot's index on its grid.
    pub period: i64,
    /// UTC of the slot's start (s), when the receiver had a clock.
    pub utc: Option<i64>,
    pub decodes: Vec<Decode>,
    /// The depth it was decoded at.
    pub depth: String,
    /// The decoding time (ms).
    pub ms: f64,
}

/// FST4's search band (Hz): the channel's audio, not WSJT-X's default
/// 600-1400 Hz window.
const FST4_BAND_HZ: (f32, f32) = (200.0, 2900.0);

/// MSK144's search around its 1500 Hz centre (Hz each side), as WSJT-X's
/// default tolerance.
const MSK144_TOL_HZ: f32 = 100.0;

/// MSK144 over a 15 s slot (`mfsk-core`'s burst scan takes 16-bit audio:
/// the slot is scaled so its peak is near full scale).
fn msk144_decode(audio: &[f32], depth: Depth) -> Vec<Decode> {
    let peak = audio.iter().fold(0.0f32, |m, x| m.max(x.abs())).max(1e-9);
    let k = 30_000.0 / peak;
    let pcm: Vec<i16> = audio.iter().map(|&x| (x * k) as i16).collect();
    mfsk_core::msk144::decode::decode_slot(&pcm, 1500.0, MSK144_TOL_HZ, depth)
        .into_iter()
        .map(|d| Decode {
            text: d.message,
            af_hz: d.freq_hz,
            snr_db: d.snr_db as f32,
            dt_s: d.tsec,
            drift_hz: None,
            wspr: None,
        })
        .collect()
}

enum Dec {
    Msk144(Depth),
    Any(Box<AnyDecoder>),
    Wspr(Box<Decoder<Wspr>>),
}

impl Dec {
    fn new(sub: Sub, depth: Depth) -> Dec {
        let mut params = default_params(sub.mode()).depth(depth);
        if sub == Sub::Fst4 {
            // WSJT-X's FST4 window is 600-1400 Hz; a monitor takes the whole channel
            params.band_hz = (FST4_BAND_HZ.0, FST4_BAND_HZ.1);
        }
        match sub {
            Sub::Wspr => Dec::Wspr(Box::new(Decoder::<Wspr>::new(params))),
            Sub::Msk144 => Dec::Msk144(depth),
            _ => Dec::Any(Box::new(AnyDecoder::new(sub.mode(), params))),
        }
    }

    fn decode(&mut self, slot: &CompletedSlot) -> Vec<Decode> {
        let input = &slot.input();
        match self {
            Dec::Msk144(depth) => msk144_decode(&slot.audio, *depth),
            Dec::Any(d) => d
                .decode(input)
                .rows
                .into_iter()
                .map(|r| Decode {
                    text: r.decoded.text,
                    af_hz: r.decoded.freq_hz,
                    snr_db: r.decoded.snr_db,
                    dt_s: r.decoded.dt_sec,
                    drift_hz: None,
                    wspr: None,
                })
                .collect(),
            Dec::Wspr(d) => d
                .decode(input)
                .rows
                .into_iter()
                .map(|r| Decode {
                    wspr: Some(WsprFields::of(&r.native.message, &r.decoded.text)),
                    text: r.decoded.text,
                    af_hz: r.decoded.freq_hz,
                    snr_db: r.decoded.snr_db,
                    dt_s: r.decoded.dt_sec,
                    drift_hz: Some(r.native.drift_hz),
                })
                .collect(),
        }
    }
}

/// `Auto` for one mode: Normal, down to Fast when a slot period's decodes
/// took more than [`AutoDepth::DOWN`] of the period (per thread) or a slot
/// was dropped, back up after [`AutoDepth::CALM`] periods under
/// [`AutoDepth::UP`] at Fast (Normal costs about four times Fast: Pi 3,
/// busy FT8, 85 % and 21 %, spec 71.12).
#[derive(Debug, Clone, PartialEq)]
pub struct AutoDepth {
    depth: Depth,
    /// The period being summed and its decoding time (ms).
    period: Option<i64>,
    ms: f64,
    calm: u32,
}

impl Default for AutoDepth {
    fn default() -> Self {
        Self {
            depth: Depth::Normal,
            period: None,
            ms: 0.0,
            calm: 0,
        }
    }
}

impl AutoDepth {
    pub const DOWN: f64 = 0.6;
    pub const UP: f64 = 0.12;
    pub const CALM: u32 = 4;

    pub fn depth(&self) -> Depth {
        self.depth
    }

    /// A slot of `period` took `ms` to decode at `depth`; `budget_ms` is
    /// the period's length times the threads.
    pub fn observe(&mut self, period: i64, ms: f64, depth: Depth, budget_ms: f64) {
        if depth != self.depth {
            // decoded before the last change: not this depth's cost
            return;
        }
        match self.period {
            Some(p) if p == period => self.ms += ms,
            Some(p) if p > period => {}
            _ => {
                if self.period.is_some() {
                    self.judge(budget_ms);
                }
                self.period = Some(period);
                self.ms = ms;
            }
        }
        // a single period over the line need not wait for the next
        if self.depth == Depth::Normal && self.ms > Self::DOWN * budget_ms {
            self.down();
        }
    }

    /// A slot of this mode was dropped unread.
    pub fn dropped(&mut self) {
        self.down();
    }

    fn judge(&mut self, budget_ms: f64) {
        let share = self.ms / budget_ms.max(1.0);
        if self.depth == Depth::Fast {
            if share < Self::UP {
                self.calm += 1;
                if self.calm >= Self::CALM {
                    self.depth = Depth::Normal;
                    self.calm = 0;
                    self.period = None;
                }
            } else {
                self.calm = 0;
            }
        }
    }

    fn down(&mut self) {
        if self.depth != Depth::Fast {
            self.depth = Depth::Fast;
            self.calm = 0;
            self.period = None;
            self.ms = 0.0;
        }
    }
}

/// A channel: its owner, dial and mode.
type Key = (u64, u64, Sub);

fn key(j: &Job) -> Key {
    (j.owner, j.slot.dial.hz.round() as u64, j.slot.dial.sub)
}

#[derive(Default)]
struct State {
    queue: Vec<Job>,
    done: Vec<Done>,
    dropped: u64,
    /// The decoders not in use, with their depth; one being used is out.
    decoders: HashMap<Key, (Depth, Dec)>,
    busy: Vec<Key>,
    auto: HashMap<Sub, AutoDepth>,
    stop: bool,
}

impl State {
    fn depth(&self, sub: Sub, pref: Pref) -> Depth {
        match pref {
            Pref::Auto => self.auto.get(&sub).map_or(Depth::Normal, AutoDepth::depth),
            Pref::Fast => Depth::Fast,
            Pref::Normal => Depth::Normal,
            Pref::Deep => Depth::Deep,
        }
    }
}

struct Shared {
    state: Mutex<State>,
    cv: Condvar,
    threads: usize,
}

/// The worker.
pub struct Worker {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);

/// A new owner id (one per processor).
pub fn new_owner() -> u64 {
    NEXT_OWNER.fetch_add(1, Ordering::Relaxed)
}

/// The program's worker: a quarter of the cores (at least one, at most
/// four), started at first use.
pub fn shared() -> &'static Worker {
    static W: OnceLock<Worker> = OnceLock::new();
    W.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Worker::new((cores / 4).clamp(1, 4))
    })
}

fn lock(s: &Shared) -> std::sync::MutexGuard<'_, State> {
    s.state.lock().unwrap_or_else(|e| e.into_inner())
}

impl Worker {
    /// With `threads` decoding threads; 0 decodes only in [`Worker::step`]
    /// (the tests).
    pub fn new(threads: usize) -> Self {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::default()),
            cv: Condvar::new(),
            threads: threads.max(1),
        });
        let threads = (0..threads)
            .map(|i| {
                let s = Arc::clone(&shared);
                std::thread::Builder::new()
                    .name(format!("wsjt-dec{i}"))
                    .spawn(move || while run_one(&s, true) {})
                    .expect("a thread")
            })
            .collect();
        Self { shared, threads }
    }

    /// Queue a slot. One of the same channel still waiting is dropped.
    pub fn submit(&self, job: Job) {
        let mut st = lock(&self.shared);
        let k = key(&job);
        let sub = job.slot.dial.sub;
        let before = st.queue.len();
        st.queue.retain(|j| key(j) != k);
        let dropped = before - st.queue.len();
        if dropped > 0 {
            st.dropped += dropped as u64;
            if job.depth == Pref::Auto {
                st.auto.entry(sub).or_default().dropped();
            }
        }
        st.queue.push(job);
        drop(st);
        self.shared.cv.notify_one();
    }

    /// Decode one waiting slot on this thread; false when none waits.
    pub fn step(&self) -> bool {
        run_one(&self.shared, false)
    }

    /// Everything decoded since the last call (the tests).
    pub fn take(&self) -> Vec<Done> {
        std::mem::take(&mut lock(&self.shared).done)
    }

    /// What `owner`'s slots gave since the last call.
    pub fn take_for(&self, owner: u64) -> Vec<Done> {
        let mut st = lock(&self.shared);
        let (mine, rest) = std::mem::take(&mut st.done)
            .into_iter()
            .partition(|d| d.owner == owner);
        st.done = rest;
        mine
    }

    /// `owner`'s slots waiting or being decoded.
    pub fn pending(&self, owner: u64) -> usize {
        let st = lock(&self.shared);
        st.queue.iter().filter(|j| j.owner == owner).count()
            + st.busy.iter().filter(|k| k.0 == owner).count()
    }

    /// Wait up to `limit` for `owner`'s slots (a processor at its end).
    pub fn wait_for(&self, owner: u64, limit: Duration) {
        let t = Instant::now();
        while self.pending(owner) > 0 && t.elapsed() < limit {
            if self.threads.is_empty() {
                if !self.step() {
                    break;
                }
            } else {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }

    /// `owner` is gone: its waiting slots, results and decoders go.
    pub fn forget(&self, owner: u64) {
        let mut st = lock(&self.shared);
        st.queue.retain(|j| j.owner != owner);
        st.done.retain(|d| d.owner != owner);
        st.decoders.retain(|k, _| k.0 != owner);
    }

    /// Slots dropped unread so far.
    pub fn dropped(&self) -> u64 {
        lock(&self.shared).dropped
    }

    /// Slots waiting.
    pub fn waiting(&self) -> usize {
        lock(&self.shared).queue.len()
    }

    /// The depth `Auto` uses for a mode now.
    pub fn auto_depth(&self, sub: Sub) -> Depth {
        lock(&self.shared).depth(sub, Pref::Auto)
    }

    /// The decoding threads.
    pub fn threads(&self) -> usize {
        self.shared.threads
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        {
            let mut st = lock(&self.shared);
            st.stop = true;
            st.queue.clear();
        }
        self.shared.cv.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Take the next slot (the shortest mode first, then the oldest) whose
/// channel is not being decoded, decode it, file the result. `wait`: block
/// until there is one; false when stopping (or, not waiting, none waits).
fn run_one(s: &Shared, wait: bool) -> bool {
    let mut st = lock(s);
    let idx = loop {
        if st.stop {
            return false;
        }
        let pick = st
            .queue
            .iter()
            .enumerate()
            .filter(|(_, j)| !st.busy.contains(&key(j)))
            .min_by(|(_, a), (_, b)| {
                a.slot
                    .dial
                    .sub
                    .period_s()
                    .total_cmp(&b.slot.dial.sub.period_s())
                    .then(a.slot.slot.period.cmp(&b.slot.slot.period))
            })
            .map(|(i, _)| i);
        match pick {
            Some(i) => break i,
            None if wait => st = s.cv.wait(st).unwrap_or_else(|e| e.into_inner()),
            None => return false,
        }
    };
    let job = st.queue.remove(idx);
    let k = key(&job);
    let sub = job.slot.dial.sub;
    let depth = st.depth(sub, job.depth);
    let mut dec = match st.decoders.remove(&k) {
        Some((d, dec)) if d == depth => dec,
        _ => Dec::new(sub, depth),
    };
    st.busy.push(k);
    drop(st);

    let t = Instant::now();
    let decodes = dec.decode(&job.slot.slot);
    let ms = t.elapsed().as_secs_f64() * 1e3;

    let mut st = lock(s);
    st.busy.retain(|b| *b != k);
    st.decoders.insert(k, (depth, dec));
    let period = job.slot.slot.period;
    if job.depth == Pref::Auto {
        let budget = sub.period_s() * 1e3 * s.threads as f64;
        st.auto
            .entry(sub)
            .or_default()
            .observe(period, ms, depth, budget);
    }
    st.done.push(Done {
        owner: job.owner,
        dial: job.slot.dial,
        period,
        utc: job.slot.slot.utc_ns.map(|n| n.div_euclid(1_000_000_000)),
        decodes,
        depth: format!("{depth:?}"),
        ms,
    });
    drop(st);
    s.cv.notify_all();
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wsjt::rx::tests::audio;
    use mfsk_core::prelude::{ChannelId, CompletedSlot};

    fn job(owner: u64, sub: Sub, period: i64, msgs: &[(&str, f32, f64)]) -> Job {
        let n = (sub.period_s() * 12_000.0) as usize;
        let mut a = audio(sub, n, msgs, 1.0);
        // a little noise so the decoders see a floor
        let mut r = crate::wsjt::rx::tests::Noise(period as u64 + 7);
        for x in &mut a {
            *x += 0.05 * r.gauss();
        }
        let mut slot = CompletedSlot::new(ChannelId(0), sub.mode(), period, a);
        slot.dial_hz = 14_074_000.0;
        Job {
            owner,
            slot: Slot {
                dial: Dial::new(14_074_000.0, sub),
                slot,
            },
            depth: Pref::Normal,
        }
    }

    /// Each later mode (71.20) decodes a clean slot of its own.
    #[test]
    fn every_later_mode_decodes_its_slot() {
        let w = Worker::new(0);
        let cases = [
            (Sub::Fst4, "CQ LY2BOS KO24", 1.0),
            (Sub::Fst4w, "LY2BOS KO24 37", 1.0),
            (Sub::Jt9, "CQ LY2BOS KO24", 1.0),
            (Sub::Jt65, "CQ LY2BOS KO24", 1.0),
            (Sub::Q65a30, "CQ LY2BOS KO24", 0.5),
            (Sub::Q65a60, "CQ LY2BOS KO24", 0.5),
            (Sub::Msk144, "CQ LY2BOS KO24", 0.0),
        ];
        for (k, &(sub, text, start)) in cases.iter().enumerate() {
            w.submit(job(k as u64 + 1, sub, 0, &[(text, 1500.0, start)]));
        }
        while w.step() {}
        let done = w.take();
        for (k, &(sub, text, _)) in cases.iter().enumerate() {
            let d = done
                .iter()
                .find(|d| d.owner == k as u64 + 1)
                .expect("decoded");
            assert_eq!(d.dial.sub, sub);
            let texts: Vec<&str> = d.decodes.iter().map(|x| x.text.as_str()).collect();
            assert!(texts.contains(&text), "{}: {texts:?}", sub.name());
            let x = d.decodes.iter().find(|x| x.text == text).unwrap();
            assert!(
                (x.af_hz - 1500.0).abs() < 20.0,
                "{}: {} Hz",
                sub.name(),
                x.af_hz
            );
        }
    }

    #[test]
    fn a_slot_is_decoded_into_its_messages() {
        let w = Worker::new(0);
        w.submit(job(
            1,
            Sub::Ft8,
            3,
            &[
                ("CQ DL1ABC JO62", 1000.0, 0.5),
                ("OH2XYZ LY2BOS -12", 1600.0, 0.7),
            ],
        ));
        assert!(w.step());
        assert!(!w.step(), "nothing left");
        let done = w.take();
        assert_eq!(done.len(), 1);
        assert_eq!((done[0].owner, done[0].period), (1, 3));
        let mut texts: Vec<&str> = done[0].decodes.iter().map(|d| d.text.as_str()).collect();
        texts.sort();
        assert_eq!(texts, ["CQ DL1ABC JO62", "OH2XYZ LY2BOS -12"]);
        let d = done[0]
            .decodes
            .iter()
            .find(|d| d.text.starts_with("CQ"))
            .unwrap();
        assert!((d.af_hz - 1000.0).abs() < 5.0, "{}", d.af_hz);
        assert!(d.drift_hz.is_none() && d.wspr.is_none());
    }

    #[test]
    fn wspr_gives_its_fields_and_drift() {
        let w = Worker::new(0);
        w.submit(job(1, Sub::Wspr, 0, &[("LY2BOS KO24 37", 1500.0, 1.0)]));
        w.step();
        let done = w.take();
        let d = &done[0].decodes[0];
        assert_eq!(
            d.wspr,
            Some(WsprFields {
                kind: 1,
                call: "LY2BOS".into(),
                grid: "KO24".into(),
                dbm: 37
            })
        );
        assert!(d.drift_hz.is_some());
    }

    #[test]
    fn a_type_3_takes_its_call_from_the_text() {
        let m = WsprMessage::Type3 {
            callsign_hash: 1,
            grid6: "KO24ab".into(),
            power_dbm: 13,
        };
        let f = WsprFields::of(&m, "<LY2BOS> KO24ab 13");
        assert_eq!(
            (f.kind, f.call.as_str(), f.grid.as_str()),
            (3, "LY2BOS", "KO24ab")
        );
        assert_eq!(
            WsprFields::of(&m, "<...> KO24ab 13").call,
            "",
            "a hash not yet heard"
        );
    }

    #[test]
    fn a_waiting_slot_of_the_same_channel_is_dropped() {
        let w = Worker::new(0);
        w.submit(job(1, Sub::Ft8, 1, &[]));
        w.submit(job(1, Sub::Ft8, 2, &[]));
        w.submit(job(2, Sub::Ft8, 2, &[]));
        assert_eq!(w.dropped(), 1);
        assert_eq!(w.waiting(), 2);
        assert_eq!((w.pending(1), w.pending(2)), (1, 1));
        while w.step() {}
        let mut got: Vec<(u64, i64)> = w.take().into_iter().map(|d| (d.owner, d.period)).collect();
        got.sort();
        assert_eq!(got, [(1, 2), (2, 2)]);
    }

    #[test]
    fn each_owner_takes_its_own_and_a_forgotten_ones_go() {
        let w = Worker::new(0);
        w.submit(job(1, Sub::Ft4, 1, &[]));
        w.submit(job(2, Sub::Ft4, 1, &[]));
        w.submit(job(3, Sub::Ft4, 1, &[]));
        w.forget(3);
        while w.step() {}
        assert_eq!(w.take_for(2).len(), 1);
        assert_eq!(w.take_for(2).len(), 0);
        let rest = w.take();
        assert_eq!(rest.iter().map(|d| d.owner).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn the_short_modes_go_first() {
        let w = Worker::new(0);
        w.submit(job(1, Sub::Wspr, 0, &[]));
        w.submit(job(1, Sub::Ft4, 9, &[]));
        w.submit(job(1, Sub::Ft8, 5, &[]));
        let mut order = Vec::new();
        while w.step() {
            order.extend(w.take().into_iter().map(|d| d.dial.sub));
        }
        assert_eq!(order, [Sub::Ft4, Sub::Ft8, Sub::Wspr]);
    }

    #[test]
    fn the_depth_goes_with_the_job() {
        let w = Worker::new(0);
        let mut j = job(1, Sub::Ft4, 1, &[]);
        j.depth = Pref::Fast;
        w.submit(j);
        let mut j = job(1, Sub::Ft4, 2, &[]);
        j.depth = Pref::Deep;
        w.submit(j);
        w.step();
        let mut j = job(1, Sub::Ft4, 3, &[]);
        j.depth = Pref::Fast;
        w.submit(j);
        while w.step() {}
        let d: Vec<String> = w.take().into_iter().map(|d| d.depth).collect();
        assert_eq!(d, ["Deep", "Fast"], "the Fast slot 1 was replaced by 2");
    }

    #[test]
    fn auto_steps_down_when_a_period_takes_too_long_and_up_when_calm() {
        let mut a = AutoDepth::default();
        let budget = 15_000.0;
        assert_eq!(a.depth(), Depth::Normal);
        // three channels of one period, 4 s each: 80 % of the period
        a.observe(1, 4000.0, Depth::Normal, budget);
        a.observe(1, 4000.0, Depth::Normal, budget);
        assert_eq!(a.depth(), Depth::Normal, "53 % so far");
        a.observe(1, 4000.0, Depth::Normal, budget);
        assert_eq!(a.depth(), Depth::Fast);
        // a late Normal result does not count against Fast
        a.observe(1, 9000.0, Depth::Normal, budget);
        // quiet periods at Fast: after four under 12 %, Normal again
        for p in 2..=5 {
            a.observe(p, 1000.0, Depth::Fast, budget);
        }
        assert_eq!(a.depth(), Depth::Fast, "period 5 not judged yet");
        a.observe(6, 1000.0, Depth::Fast, budget);
        assert_eq!(a.depth(), Depth::Normal);
        // a busy Fast period breaks the calm
        let mut a = AutoDepth::default();
        a.dropped();
        for (p, ms) in [
            (1, 1000.0),
            (2, 1000.0),
            (3, 3000.0),
            (4, 1000.0),
            (5, 1000.0),
            (6, 1000.0),
        ] {
            a.observe(p, ms, Depth::Fast, budget);
        }
        assert_eq!(a.depth(), Depth::Fast, "only 2 calm since period 3");
    }

    #[test]
    fn a_dropped_auto_slot_steps_its_mode_down() {
        let w = Worker::new(0);
        let mut j = job(1, Sub::Ft8, 1, &[]);
        j.depth = Pref::Auto;
        w.submit(j.clone());
        j.slot.slot.period = 2;
        w.submit(j);
        assert_eq!(w.auto_depth(Sub::Ft8), Depth::Fast);
        assert_eq!(w.auto_depth(Sub::Wspr), Depth::Normal);
    }

    #[test]
    fn ft8_and_wspr_in_one_band_come_out_as_records() {
        use crate::wsjt::record::Record;
        use crate::wsjt::rx::{Receiver, tests::band};
        let fs = 48_000.0;
        let center = 14_085_000.0;
        let dials = crate::wsjt::dials::pick(
            &crate::wsjt::dials::builtin(crate::wsjt::dials::Region::R1),
            &[Sub::Ft8, Sub::Wspr],
            14_085_000.0,
            40.0,
            center,
            fs,
        )
        .chans;
        assert_eq!(
            dials.iter().map(Dial::name).collect::<Vec<_>>(),
            ["FT8 14074", "WSPR 14095.6"]
        );
        // 2 min and a little: FT8 in its first slot, a WSPR frame in the first 2 min
        let n = 123 * 12_000;
        let ft8 = audio(Sub::Ft8, n, &[("CQ LY2BOS KO24", 1500.0, 0.5)], 0.003);
        let wspr = audio(Sub::Wspr, n, &[("LY2BOS KO24 37", 1500.0, 1.0)], 0.003);
        let iq = band(
            fs,
            center,
            &[(dials[0].hz, &ft8), (dials[1].hz, &wspr)],
            0.01,
            11,
        );
        let mut rx = Receiver::new(fs, center, &dials);
        rx.set_utc0(1_800_000_000.0);
        let w = Worker::new(0);
        for b in iq.chunks(9600) {
            rx.process(b);
            for slot in rx.take() {
                w.submit(Job {
                    owner: 1,
                    slot,
                    depth: Pref::Normal,
                });
            }
            // a worker that keeps up (one that does not drops older slots)
            while w.step() {}
        }
        assert_eq!(w.dropped(), 0);
        let recs: Vec<Record> = w
            .take()
            .iter()
            .flat_map(|d| {
                d.decodes
                    .iter()
                    .map(|x| Record::from_decode(x, d.dial, d.utc.unwrap(), "Master", None))
                    .collect::<Vec<_>>()
            })
            .collect();
        let got: Vec<(Sub, i64, &str, &str)> = recs
            .iter()
            .map(|r| (r.sub, r.utc, r.call.as_str(), r.grid.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (Sub::Ft8, 1_800_000_000, "LY2BOS", "KO24"),
                (Sub::Wspr, 1_800_000_000, "LY2BOS", "KO24")
            ],
            "{:?}",
            recs.iter().map(|r| &r.text).collect::<Vec<_>>()
        );
        assert!((recs[0].af_hz - 1500.0).abs() < 5.0 && (recs[1].af_hz - 1500.0).abs() < 5.0);
        assert!(
            recs[0].dt_s.abs() < 0.3 && recs[1].dt_s.abs() < 0.5,
            "{} {}",
            recs[0].dt_s,
            recs[1].dt_s
        );
    }

    #[test]
    fn threads_decode_wait_and_stop() {
        let w = Worker::new(2);
        w.submit(job(1, Sub::Ft4, 1, &[("CQ DL1ABC JO62", 1200.0, 0.5)]));
        w.submit(job(2, Sub::Ft4, 1, &[("CQ OH2XYZ KP20", 900.0, 0.5)]));
        w.wait_for(1, Duration::from_secs(60));
        w.wait_for(2, Duration::from_secs(60));
        let done = w.take();
        assert_eq!(done.len(), 2);
        assert!(done.iter().all(|d| d.decodes.len() == 1));
        drop(w); // joins the threads
    }
}
