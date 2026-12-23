//! NAVTEX and SITOR-B (0.4.13, spec 34): the receiver, the message framing,
//! the station table, which station sent a message (0.4.44, spec 52) and
//! the records. The DSP front end feeds it channel IQ
//! from a VFO (`vfo::types::navtex`); this module knows nothing of the UI.

pub mod frame;
pub mod held;
pub mod identify;
pub mod positions;
pub mod record;
pub mod regulars;
pub mod service;
pub mod sitor;
pub mod stations;
