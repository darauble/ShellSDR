//! Several VFOs in the app (1.0.0, spec 37.5 to 37.7): each VFO of any type
//! decodes and records on its own while one of them is active.
//!
//! The application's per-VFO state (the FAX and Digital services and their
//! views' state, the DRM log, the recording's status and the session's
//! recordings) lives in `AppState`'s slots for the active VFO, as it always
//! has, so the views and keys stay as they are. The other
//! VFOs' slots are parked under their names. [`AppState::with_vfo`] runs code
//! as if VFO `i` were active: its slots are swapped in and its index made the
//! active one for the duration. Data from a VFO, the periodic work of its
//! services and its recording all go through it.
//!
//! The message services (DSC, HFDL, NAVTEX) are one per type, shared by every
//! VFO of the type (as two programs writing the same day files would be);
//! each message keeps the frequency of the VFO it came from.

use std::collections::HashMap;

use crate::app::{AppState, RecView};
use crate::engine::DataBatch;
use crate::vfo::model::Vfo;
use crate::vfo::types::DataItem;

/// One VFO's application state while it is not the active VFO.
#[derive(Default)]
pub struct VfoSlots {
    pub fax: Option<crate::fax::service::FaxService>,
    pub digital: Option<crate::digital::service::DigitalService>,
    pub fax_ui: crate::fax_app::FaxUi,
    pub digital_ui: crate::digital_app::DigitalUi,
    pub rtty: Option<crate::rtty::session::Session>,
    pub rtty_ui: crate::rtty_app::RttyUi,
    pub drm: crate::drm::DrmLog,
    pub rds: crate::rds::log::RdsStore,
    pub rds_ui: crate::rds_app::RdsUi,
    pub rds_rec: Option<crate::rds_app::RdsRec>,
    pub fm_scan: Option<crate::fm_scan_app::FmScan>,
    pub fm_found: Option<crate::fm_scan_app::ScanResult>,
    pub rec_view: Option<RecView>,
    pub rec_error: Option<String>,
    /// The Voice view's list of this session's recordings.
    pub rec_history: Vec<RecView>,
    /// What the Report counted of its FAX and Digital services.
    pub fax_done: u64,
    pub digital_seen: crate::digital::service::Totals,
    pub rtty_seen: u64,
    /// The scheduler's per-run restore state and tuning in effect (spec
    /// 37.7: per VFO).
    pub sched_prev_rec: Option<crate::record::RecChoice>,
    pub sched_prev_type: Option<String>,
    pub sched_prev_muted: Option<bool>,
    pub sched_prev_disabled: bool,
    pub sched_tuned: Option<crate::schedule::glue::SchedTuned>,
}

/// The parked slots of the VFOs that are not active, by name, and whose
/// slots `AppState` holds now.
#[derive(Default)]
pub struct Parked {
    by_name: HashMap<String, VfoSlots>,
    /// The VFO whose state is in `AppState`'s slots (empty: the first one,
    /// before anything was parked).
    owner: String,
}

impl std::fmt::Debug for Parked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Parked")
            .field("vfos", &self.by_name.keys().collect::<Vec<_>>())
            .field("owner", &self.owner)
            .finish()
    }
}

impl Parked {
    /// A VFO was renamed: its parked state follows the name.
    pub fn rename(&mut self, old: &str, new: &str) {
        if let Some(s) = self.by_name.remove(old) {
            self.by_name.insert(new.to_string(), s);
        }
        if self.owner == old {
            self.owner = new.to_string();
        }
    }

    /// The scheduler's tuning in effect on a VFO that is not active.
    pub fn sched_tuned(&self, name: &str) -> Option<&crate::schedule::glue::SchedTuned> {
        self.by_name.get(name).and_then(|s| s.sched_tuned.as_ref())
    }

    /// The recording status of a VFO that is not active (its block's
    /// `[Stop]` line).
    pub fn rec_view(&self, name: &str) -> Option<&RecView> {
        self.by_name.get(name).and_then(|s| s.rec_view.as_ref())
    }
}

/// `name` made safe for a file name: letters, digits, `-` and `_` stay,
/// anything else becomes `_`.
pub fn file_safe(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

impl AppState {
    fn take_slots(&mut self) -> VfoSlots {
        VfoSlots {
            fax: self.fax.take(),
            digital: self.digital.take(),
            fax_ui: std::mem::take(&mut self.fax_ui),
            digital_ui: std::mem::take(&mut self.digital_ui),
            rtty: self.rtty.take(),
            rtty_ui: std::mem::take(&mut self.rtty_ui),
            drm: std::mem::take(&mut self.drm),
            rds: std::mem::take(&mut self.rds),
            rds_ui: std::mem::take(&mut self.rds_ui),
            rds_rec: self.rds_rec.take(),
            fm_scan: self.fm_scan.take(),
            fm_found: self.fm_found.take(),
            rec_view: self.rec_view.take(),
            rec_error: self.rec_error.take(),
            rec_history: std::mem::take(&mut self.rec_history),
            fax_done: std::mem::take(&mut self.report_seen.fax_done),
            digital_seen: std::mem::take(&mut self.report_seen.digital),
            rtty_seen: std::mem::take(&mut self.report_seen.rtty_chars),
            sched_prev_rec: self.sched_prev_rec.take(),
            sched_prev_type: self.sched_prev_type.take(),
            sched_prev_muted: self.sched_prev_muted.take(),
            sched_prev_disabled: std::mem::take(&mut self.sched_prev_disabled),
            sched_tuned: self.sched_tuned.take(),
        }
    }

    fn put_slots(&mut self, s: VfoSlots) {
        self.fax = s.fax;
        self.digital = s.digital;
        self.fax_ui = s.fax_ui;
        self.digital_ui = s.digital_ui;
        self.rtty = s.rtty;
        self.rtty_ui = s.rtty_ui;
        self.drm = s.drm;
        self.rds = s.rds;
        self.rds_ui = s.rds_ui;
        self.rds_rec = s.rds_rec;
        self.fm_scan = s.fm_scan;
        self.fm_found = s.fm_found;
        self.rec_view = s.rec_view;
        self.rec_error = s.rec_error;
        self.rec_history = s.rec_history;
        self.report_seen.fax_done = s.fax_done;
        self.report_seen.digital = s.digital_seen;
        self.report_seen.rtty_chars = s.rtty_seen;
        self.sched_prev_rec = s.sched_prev_rec;
        self.sched_prev_type = s.sched_prev_type;
        self.sched_prev_muted = s.sched_prev_muted;
        self.sched_prev_disabled = s.sched_prev_disabled;
        self.sched_tuned = s.sched_tuned;
    }

    /// Bring the slots in line with the active VFO: park the ones of the
    /// VFO that held them, take out the active one's. Parked state of a VFO
    /// that is gone is dropped.
    pub fn sync_slots(&mut self) {
        let active = self.radio.active().name.clone();
        if self.parked.owner.is_empty() {
            self.parked.owner = active.clone();
        }
        if self.parked.owner != active {
            let held = self.take_slots();
            let owner = std::mem::replace(&mut self.parked.owner, active.clone());
            if self.radio.index_of(&owner).is_some() {
                self.parked.by_name.insert(owner, held);
            }
            let mine = self.parked.by_name.remove(&active).unwrap_or_default();
            self.put_slots(mine);
        }
        let names: Vec<String> = self.radio.vfos().iter().map(|v| v.name.clone()).collect();
        self.parked.by_name.retain(|n, _| names.contains(n));
    }

    /// Run `f` as if VFO `i` were the active VFO: its index is the active
    /// one and its slots are in place; afterwards everything is as it was
    /// (the focus and the Work Area stop too).
    /// The RDS station name and song of VFO `i` (0.6.7-b), when it hears
    /// one: from its slots, parked or not.
    pub fn rds_of(&self, i: usize) -> Option<(String, Option<(String, String)>)> {
        let v = self.radio.vfos().get(i)?;
        let store = if i == self.radio.active_index() {
            &self.rds
        } else {
            &self.parked.by_name.get(&v.name)?.rds
        };
        let info = store.now.as_ref()?;
        info.pi?;
        let name = store
            .log(v.frequency_hz)
            .and_then(|l| l.station_name())
            .unwrap_or_else(|| info.ps.trim().to_string());
        Some((name, info.song.clone()))
    }

    pub fn with_vfo<R>(&mut self, i: usize, f: impl FnOnce(&mut Self) -> R) -> R {
        self.sync_slots();
        let a = self.radio.active_index();
        if i == a || i >= self.radio.vfos().len() {
            return f(self);
        }
        let name = self.radio.vfos()[i].name.clone();
        let nav = self.nav;
        let held = self.take_slots();
        let mine = self.parked.by_name.remove(&name).unwrap_or_default();
        self.put_slots(mine);
        self.radio.swap_active_index(i);
        let r = f(self);
        self.radio.swap_active_index(a);
        let mine = self.take_slots();
        self.put_slots(held);
        if self.radio.index_of(&name).is_some() {
            self.parked.by_name.insert(name, mine);
        }
        self.nav = nav;
        r
    }

    /// Decoded data from the engine, for the VFO it names (None or a name
    /// not known: the active VFO, as from a server).
    pub fn receive_vfo_data(&mut self, vfo: Option<&str>, items: Vec<DataItem>, now: f64) {
        let i = vfo
            .and_then(|n| self.radio.index_of(n))
            .unwrap_or(self.radio.active_index());
        self.with_vfo(i, |s| s.receive_data(items, now));
    }

    /// What a stopped engine still had, by VFO.
    pub fn receive_batches(&mut self, batches: Vec<DataBatch>, now: f64) {
        for (vfo, items) in batches {
            self.receive_vfo_data(vfo.as_deref(), items, now);
        }
    }

    /// The periodic work of the stream services of the VFOs that are not
    /// active (a FAX picture growing, a Digital receiver following its
    /// signal).
    pub fn sync_background(&mut self, now: i64) {
        let a = self.radio.active_index();
        for i in 0..self.radio.vfos().len() {
            if i != a {
                self.with_vfo(i, |s| {
                    s.sync_fax(now);
                    s.sync_digital(now);
                    s.sync_rtty(now);
                });
            }
        }
    }

    /// Whether a message service of `vfo_type` is wanted: the active VFO or
    /// an enabled one is of that type (and the type is in this build).
    pub fn vfo_type_live(&self, vfo_type: &str) -> bool {
        self.type_vfo(vfo_type).is_some()
    }

    /// The VFO a shared service of `vfo_type` takes its settings from: the
    /// active VFO when it is of the type, else the first enabled one.
    pub fn type_vfo(&self, vfo_type: &str) -> Option<&Vfo> {
        let ok = |v: &&Vfo| v.vfo_type == vfo_type && v.type_def().is_some();
        let a = self.radio.active();
        if ok(&a) {
            return Some(a);
        }
        self.radio.vfos().iter().filter(|v| v.enabled).find(ok)
    }

    /// The prefix the active VFO's recording files get so they do not clash
    /// with another VFO's (1.0.0): its file-safe name, when it is not
    /// Master, its template has no `$n`, and another VFO that records would
    /// name its files the same at the same instant.
    pub fn rec_clash_prefix(&self) -> Option<String> {
        use crate::record::RecKind;
        use crate::record::naming::{NameFields, UtcDateTime, expand};
        let a = self.radio.active_index();
        let me = self.radio.active();
        if a == 0 || me.rec_template.contains("$n") {
            return None;
        }
        let center = self.center_hz() as f64;
        let at = UtcDateTime::from_unix(0);
        // The names each output it records would get at the same instant,
        // with whether it is the whole span's baseband.
        let names = |v: &Vfo| -> Vec<(bool, String)> {
            let token = v.type_def().map_or("audio", |t| t.native_token());
            let mode = v.mode_label();
            v.rec
                .kinds()
                .into_iter()
                .map(|kind| {
                    let whole = kind == RecKind::Baseband && !v.rec.minimize;
                    let freq = if whole { center } else { v.frequency_hz as f64 };
                    let name = expand(
                        &v.rec_template,
                        &NameFields {
                            kind,
                            native_token: token,
                            freq_hz: freq,
                            time: at,
                            mode: &mode,
                            vfo_name: &v.name,
                            ps: "",
                            pi: "",
                        },
                    );
                    (whole, name)
                })
                .collect()
        };
        let mine = names(me);
        // Two whole basebands never run at once (one VFO records it).
        let clash = self
            .radio
            .vfos()
            .iter()
            .enumerate()
            .filter(|(j, v)| *j != a && v.recording)
            .any(|(_, v)| {
                names(v)
                    .iter()
                    .any(|(wj, nj)| mine.iter().any(|(wi, ni)| ni == nj && !(*wi && *wj)))
            });
        clash.then(|| file_safe(&me.name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> AppState {
        let mut s = AppState::default();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship 2", c, r).unwrap();
        s.radio.focus_vfo(0);
        s
    }

    #[test]
    fn the_slots_follow_the_active_vfo_and_with_vfo_lends_them() {
        let mut s = two();
        s.rec_error = Some("Master's".into());
        s.sync_slots();
        s.radio.focus_vfo(1);
        s.sync_slots();
        assert_eq!(s.rec_error, None, "Ship 2 has its own");
        s.rec_error = Some("Ship's".into());
        let seen = s.with_vfo(0, |s| {
            assert_eq!(s.radio.active().name, "Master");
            s.rec_error.clone()
        });
        assert_eq!(seen.as_deref(), Some("Master's"));
        assert_eq!(s.rec_error.as_deref(), Some("Ship's"));
        assert_eq!(s.radio.active().name, "Ship 2");
        s.radio.focus_vfo(0);
        s.sync_slots();
        assert_eq!(s.rec_error.as_deref(), Some("Master's"));
    }

    #[test]
    fn data_goes_to_the_service_of_the_vfo_it_came_from() {
        use crate::vfo::types::DRM;
        let mut s = two();
        s.radio.focus_vfo(1);
        s.radio.set_type(DRM);
        s.radio.focus_vfo(0);
        let item = || {
            DataItem::DrmStatus(Box::new(crate::drm::DrmInfo {
                text: "Hello".into(),
                ..Default::default()
            }))
        };
        s.receive_vfo_data(Some("Ship 2"), vec![item()], 100.0);
        assert!(s.drm.info.is_none(), "Master is not DRM");
        s.radio.focus_vfo(1);
        s.sync_slots();
        assert!(s.drm.info.is_some(), "Ship 2's DRM log has it");
    }

    #[test]
    fn a_message_service_lives_while_any_vfo_is_of_its_type() {
        use crate::vfo::types::DSC;
        let mut s = two();
        assert!(!s.vfo_type_live(DSC));
        s.radio.focus_vfo(1);
        s.radio.set_type(DSC);
        s.radio.focus_vfo(0);
        assert!(s.vfo_type_live(DSC));
        assert_eq!(s.type_vfo(DSC).unwrap().name, "Ship 2");
        s.sync_dsc(1_000, false);
        assert!(s.dsc.is_some(), "Master is Voice, Ship 2 decodes DSC");
        s.radio.set_enabled(1, false);
        s.sync_dsc(1_001, false);
        assert!(s.dsc.is_none());
    }

    #[test]
    fn a_name_clash_with_another_recording_vfo_prefixes_the_file_safe_name() {
        let mut s = two();
        s.radio.focus_vfo(1);
        // the same frequency and template as Master
        s.radio.active_mut_freq(s.radio.vfos()[0].frequency_hz);
        assert_eq!(s.rec_clash_prefix(), None, "Master does not record");
        s.with_vfo(0, |s| s.radio.toggle_recording());
        assert_eq!(s.rec_clash_prefix().as_deref(), Some("Ship_2"));
        // a template with the VFO's name never clashes
        s.radio.set_rec_template("$n_$t_$f");
        assert_eq!(s.rec_clash_prefix(), None);
        s.radio.set_rec_template("");
        // another frequency tells them apart ($f)
        s.radio
            .active_mut_freq(s.radio.vfos()[0].frequency_hz + 5_000);
        assert_eq!(s.rec_clash_prefix(), None);
        // the whole baseband is one VFO's at a time: no clash there
        s.radio.toggle_rec(crate::vfo::radio::RadioField::RecNative);
        s.radio
            .toggle_rec(crate::vfo::radio::RadioField::RecBaseband);
        s.with_vfo(0, |s| {
            s.radio.toggle_recording();
            s.radio.toggle_rec(crate::vfo::radio::RadioField::RecNative);
            s.radio
                .toggle_rec(crate::vfo::radio::RadioField::RecBaseband);
            s.radio.toggle_recording();
        });
        assert_eq!(s.rec_clash_prefix(), None);
        // Master never gets one
        s.radio.active_mut_freq(s.radio.vfos()[0].frequency_hz);
        s.radio.toggle_recording();
        s.with_vfo(0, |s| assert_eq!(s.rec_clash_prefix(), None));
        assert_eq!(file_safe("DSC 8M/ä"), "DSC_8M_ä");
    }
}
