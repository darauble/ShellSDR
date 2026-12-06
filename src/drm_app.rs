//! The DRM VFO on the UI side (0.4.10, spec 30): the receiver's status from
//! the engine into [`crate::drm::DrmLog`], and choosing a service.

use crate::app::AppState;
use crate::vfo::types::{DRM, DataItem, drm};

impl AppState {
    /// Whether the active VFO is a DRM receiver.
    pub fn drm_active(&self) -> bool {
        self.radio.active().vfo_type == DRM
    }

    /// DRM status from the engine (`now`: seconds since the epoch).
    pub fn drm_receive(&mut self, items: Vec<DataItem>, now: f64) {
        if !self.drm_active() {
            return;
        }
        let freq = self.radio.active().frequency_hz;
        for item in items {
            if let DataItem::DrmStatus(info) = item {
                self.drm.update(*info, freq, now as i64);
            }
        }
    }

    /// Decode service `i` (0..3) of the multiplex: the VFO's setting, which
    /// the engine applies without restarting the receiver.
    pub fn drm_select_service(&mut self, i: u8) {
        if !self.drm_active() {
            return;
        }
        let mut s = self.radio.active().type_settings();
        s.insert(drm::SERVICE.into(), serde_json::json!(i.min(3)));
        self.radio.set_active_type_settings(&s);
    }

    /// The service the VFO is set to decode.
    pub fn drm_service(&self) -> u8 {
        drm::service(&self.radio.active().type_settings())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drm::DrmInfo;

    #[test]
    fn status_reaches_the_log_only_for_a_drm_vfo() {
        let mut s = AppState::default();
        let item = || {
            DataItem::DrmStatus(Box::new(DrmInfo {
                text: "Hello".into(),
                ..Default::default()
            }))
        };
        s.drm_receive(vec![item()], 100.0);
        assert!(s.drm.info.is_none(), "not a DRM VFO");
        s.radio.set_type(DRM);
        s.drm_receive(vec![item()], 100.0);
        assert!(s.drm.info.is_some());
        assert_eq!(s.drm.texts.len(), 1);
        s.drm_select_service(2);
        assert_eq!(s.drm_service(), 2);
        s.drm_select_service(9);
        assert_eq!(s.drm_service(), 3);
    }
}
