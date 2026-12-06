//! The SoapySDR source in a build without SoapySDR (no cargo feature
//! `soapy`: the Windows network client, spec 56): no devices, nothing opens.
//! The same names as `soapy.rs`, so the rest builds unchanged.

use num_complex::Complex32;

use super::{Capabilities, DeviceInfo, SourceError};

const NONE: &str = "this ShellSDR was built without SoapySDR";

/// No devices.
pub fn enumerate() -> Vec<DeviceInfo> {
    Vec::new()
}

pub fn enumerate_with_timeout(_timeout: std::time::Duration) -> Option<Vec<DeviceInfo>> {
    Some(Vec::new())
}

/// Never made: `open` always fails.
pub enum SoapySource {}

/// Never made: no source starts a stream.
pub enum RxStream<T> {
    #[allow(dead_code)]
    Never(std::convert::Infallible, std::marker::PhantomData<T>),
}

impl<T> RxStream<T> {
    fn never(&self) -> ! {
        match *self {
            RxStream::Never(n, _) => match n {},
        }
    }

    pub fn mtu(&self) -> Result<usize, Error> {
        self.never()
    }

    pub fn read(&mut self, _buf: &mut [&mut [T]], _timeout_us: i64) -> Result<usize, Error> {
        self.never()
    }

    pub fn deactivate(&mut self, _time_ns: Option<i64>) -> Result<(), Error> {
        self.never()
    }
}

/// As `soapysdr::Error`.
pub struct Error {
    pub code: ErrorCode,
}

/// As `soapysdr::ErrorCode`.
#[derive(PartialEq, Eq)]
pub enum ErrorCode {
    Overflow,
}

impl SoapySource {
    pub fn open(_args: &str) -> Result<Self, SourceError> {
        Err(SourceError::Open(NONE.into()))
    }

    pub fn capabilities(&self) -> &Capabilities {
        match *self {}
    }

    pub fn sample_rate(&self) -> f64 {
        match *self {}
    }

    pub fn set_sample_rate(&mut self, _hz: f64) -> Result<(), SourceError> {
        match *self {}
    }

    pub fn set_frequency(&mut self, _hz: f64) -> Result<(), SourceError> {
        match *self {}
    }

    pub fn set_bandwidth(&mut self, _hz: f64) -> Result<(), SourceError> {
        match *self {}
    }

    pub fn set_gain_element(&mut self, _name: &str, _db: f64) -> Result<(), SourceError> {
        match *self {}
    }

    pub fn set_agc(&mut self, _on: bool) -> Result<(), SourceError> {
        match *self {}
    }

    pub fn set_antenna(&mut self, _name: &str) -> Result<(), SourceError> {
        match *self {}
    }

    pub fn start_stream(&self) -> Result<RxStream<Complex32>, SourceError> {
        match *self {}
    }
}
