//! RTTY (0.4.29): Baudot FSK at any speed and shift, the receiver ported
//! from fldigi; the station table and which station sent an entry
//! (0.4.44). The DSP front end feeds it channel IQ from a VFO
//! (`vfo::types::rtty`); this module knows nothing of the UI.

pub mod baudot;
pub mod decoder;
pub mod messages;
pub mod pairs;
pub mod regulars;
pub mod session;
pub mod stations;
