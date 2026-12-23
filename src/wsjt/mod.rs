//! The WSJT type's core (spec 71, step 2): FT8, FT4 and WSPR decoded with
//! `mfsk-core`, every dial of the ticked modes in the span at once.
//!
//! - [`dials`]: the dial table (WSJT-X's, 71.12), the user's dials, which
//!   of them a VFO decodes.
//! - [`rx`]: a band's channels cut by `dsp::band` and cut into slots on UTC
//!   by `mfsk-core`'s `IqReceiver`.
//! - [`worker`]: the decode worker, slots of every VFO of the type.
//! - [`msg`] and [`grid`]: what a decoded text says, where a locator is.
//! - [`record`]: one decode as a line of the day file.

pub mod dials;
pub mod grid;
pub mod msg;
pub mod record;
pub mod regulars;
pub mod rx;
pub mod service;
pub mod tele;
pub mod worker;

pub use dials::{Dial, Sub};

use serde::{Deserialize, Serialize};

/// A WSJT VFO's state, about twice a second (the processor's `WsjtStatus`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Status {
    /// The channels decoded and each one's level since the last status
    /// (dBFS).
    pub channels: Vec<(Dial, f32)>,
    /// Dials inside the span left out: the band's center in their audio.
    pub on_center: Vec<Dial>,
    /// Dials inside the span past the channel limit.
    pub over: usize,
    /// The VFO's slots waiting or being decoded.
    pub pending: usize,
    /// Slots dropped unread (the whole program's worker).
    pub dropped: u64,
    /// The worker's threads.
    pub threads: usize,
    /// The depth each ticked mode decodes at now (`Auto` resolved).
    pub depth: Vec<(Sub, String)>,
}
