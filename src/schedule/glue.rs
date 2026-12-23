//! The scheduler wired into `AppState` (pure; the event loop calls in).
//!
//! `schedule_tick` runs the planner against the app's own desired-state
//! switches (source Running, Master recording) and applies its effects the
//! same way the user's clicks do; the existing engine and recorder
//! reconcilers in `ui::run` then make the hardware follow. A job tunes the
//! Master VFO to its bookmark: the source center and the VFO go to the
//! bookmark frequency, with its mode and per-mode settings (user decision).
//! A Record job then records; a Tune job stops there. A muting job mutes the
//! VFO while it runs and gives it its own mute back afterwards.

use std::path::PathBuf;

use crate::app::{AppState, PopupTarget, RunState};
use crate::freq::FreqEntry;
use crate::schedule::editor::{SchedEditorOutcome, ScheduleEditor};
use crate::schedule::group_editor::{GroupEditor, GroupOutcome, Member};
use crate::schedule::job::After;
use crate::schedule::job::{Job, JobAction, OWN};
use crate::schedule::module::{SchedRequest, ScheduleModule};
use crate::schedule::planner::{Effect, Inputs, JobState, Wait};
use crate::schedule::window::{Window, weekday_of_day};
use crate::ui::popup::ListPopup;

/// The scheduler's tuning in effect (0.4.11): the job whose bookmark it set
/// by a Tune only fire, a "Then" or a resume, while the VFO stays on it.
#[derive(Debug, Clone, PartialEq)]
pub struct SchedTuned {
    pub job_id: u64,
    /// When it was set (Unix seconds).
    pub since: u64,
    /// The Record job it was set after ("Then"), if any.
    pub after: Option<String>,
    /// The VFO as it was set: a retune or another type ends it.
    pub frequency_hz: u64,
    pub vfo_type: String,
}

impl AppState {
    // ── Persistence ──────────────────────────────────────────────────────

    /// Load the instance's schedule file (startup). Returns a warning when it
    /// was unreadable or malformed (an empty schedule is used).
    pub fn load_schedule(&mut self, path: PathBuf) -> Option<String> {
        self.load_schedule_with_legacy(path, None, None)
    }

    /// As [`AppState::load_schedule`], migrating from the 0.2.x file `v2`
    /// (or the 0.1.x `legacy` behind it) when `path` does not exist yet
    /// (spec 13.9, 19.8). A schedule that needs a newer build is never saved.
    pub fn load_schedule_with_legacy(
        &mut self,
        path: PathBuf,
        v2: Option<PathBuf>,
        legacy: Option<PathBuf>,
    ) -> Option<String> {
        let l = crate::schedule::store::load(&path, v2.as_deref(), legacy.as_deref());
        self.schedule = ScheduleModule::from_doc(l.doc);
        self.schedule_read_only = l.read_only;
        if l.read_only {
            self.note_file_warning(l.warning.clone());
        }
        self.schedule_path = Some(path);
        l.warning
    }

    /// Save the schedule when it changed. Returns a warning on failure.
    pub fn sync_schedule(&mut self) -> Option<String> {
        if !self.schedule.take_dirty() || self.schedule_read_only {
            return None;
        }
        let path = self.schedule_path.as_ref()?;
        self.schedule
            .to_doc()
            .save(path)
            .err()
            .map(|e| format!("cannot save schedule {}: {e}", path.display()))
    }

    // ── Running the scheduler ────────────────────────────────────────────

    /// The app's switches as the planner sees them.
    pub fn sched_inputs(&self) -> Inputs {
        let vfos = self.radio.vfos();
        Inputs {
            now: self.now_secs,
            running: self.run == RunState::Running,
            recording: vfos
                .iter()
                .filter(|v| v.recording || self.sched_holds(v))
                .map(sched_lane_of)
                .collect(),
            vfos: vfos.iter().map(sched_lane_of).collect(),
            free: crate::vfo::radio::MAX_VFOS.saturating_sub(vfos.len()),
        }
    }

    /// Whether a Record job runs on `v` without a recording switched on: a
    /// type that always writes its messages (DSC, HFDL, NAVTEX) and no
    /// baseband only holds the tuning for its window (spec 14.7). It runs
    /// while the VFO keeps the job's type; the user ends it by changing the
    /// type (or removing a job's own VFO). Without this the planner took
    /// the missing recording for the user's Stop and skipped the job a
    /// minute after it started.
    fn sched_holds(&self, v: &crate::vfo::model::Vfo) -> bool {
        let sch = &self.schedule.scheduler;
        let Some(id) = sch.current_on(&sched_lane_of(v)) else {
            return false;
        };
        sch.jobs.iter().find(|j| j.id == id).is_some_and(|j| {
            j.records()
                && !j.record_baseband
                && v.vfo_type == j.tuning.vfo_type
                && crate::vfo::types::usable(&j.tuning.vfo_type)
                    .is_some_and(|t| t.native_always_on())
        })
    }

    /// The VFO of planner lane `lane`: a VFO's name, or a job's own VFO.
    pub fn sched_vfo_index(&self, lane: &str) -> Option<usize> {
        match crate::schedule::job::own_lane_job(lane) {
            Some(id) => self.radio.job_vfo(id),
            None => self.radio.index_of(lane),
        }
    }

    /// The VFO job `job` runs on now: its VFO, or its own VFO while it
    /// runs.
    pub fn sched_job_vfo(&self, job: &Job) -> Option<usize> {
        self.sched_vfo_index(&job.lane())
    }

    /// `2 DSC 8M`, `(own)` for a job's own VFO not made, `DSC 8M (gone)`.
    pub fn sched_job_vfo_label(&self, job: &Job) -> String {
        match self.sched_job_vfo(job) {
            Some(i) => format!("{} {}", i + 1, self.radio.vfos()[i].name),
            None if job.is_own() => OWN.to_string(),
            None => format!("{} (gone)", job.vfo),
        }
    }

    /// Remove the VFOs made for jobs whose run is over (the window ended,
    /// the user stopped it, the scheduler was switched off or the list
    /// deactivated).
    fn sched_drop_own_vfos(&mut self) {
        let running = self.schedule.scheduler.current_jobs();
        while let Some(i) = self
            .radio
            .vfos()
            .iter()
            .position(|v| v.job.is_some_and(|id| !running.contains(&id)))
        {
            self.remove_vfo_now(i);
        }
    }

    /// The center job `job` would set when it starts, when that moves it
    /// (spec 37.7): its fixed center or its bookmark's frequency with
    /// `center` on; off, the bookmark's frequency only when its channel is
    /// outside the span.
    pub fn sched_center_for(&self, job: &Job) -> Option<u64> {
        // A Turn off job never moves the center.
        if job.turns_off() {
            return None;
        }
        let t = job.resolve_tuning(&self.bookmarks.store);
        let (lo, hi) = self.freq_band();
        let hz = t.frequency_hz.clamp(lo, hi);
        let now = self.center_hz();
        let rate = self.display_span_hz();
        let wanted = job.wanted_center(hz).or_else(|| {
            let outside = (hz as f64 - now as f64).abs() > 0.45 * rate;
            outside.then_some(hz)
        })?;
        // The center follows unless it is locked to a playing file.
        let (clo, chi) = self.center_band();
        let c = wanted.clamp(clo, chi);
        (c != now).then_some(c)
    }

    /// `N name`: a VFO (or a planner lane) as the scheduler's messages
    /// name it; `(own)` for a job's own VFO not made yet.
    pub fn sched_vfo_label(&self, name: &str) -> String {
        match self.sched_vfo_index(name) {
            Some(i) => format!("{} {}", i + 1, self.radio.vfos()[i].name),
            None if crate::schedule::job::own_lane_job(name).is_some() => {
                crate::schedule::job::OWN.to_string()
            }
            None => name.to_string(),
        }
    }

    /// Switched on or a list activated: restore the current job. An open
    /// Record job starts at this tick (its skip is forgotten); otherwise the
    /// Tune job that fired last is applied again, starting the source with
    /// Auto start/stop.
    fn sched_resume(&mut self, now: u64) {
        for r in self.schedule.scheduler.resume(now) {
            self.sched_resume_one(r);
        }
    }

    /// Restore one VFO's tuning in effect.
    fn sched_resume_one(&mut self, r: crate::schedule::planner::Resumed) {
        use crate::report::model::{Category, Level};
        let (job, at) = (r.job, r.at);
        // A Tune job never retunes a running recording (spec 9b).
        if self
            .radio
            .vfos()
            .iter()
            .find(|v| v.name == job.vfo)
            .is_none_or(|v| v.recording)
        {
            return;
        }
        if self.schedule.scheduler.auto_source && self.run != RunState::Running {
            self.run = RunState::Running;
        }
        let when = self.sched_when(at);
        let how = match &r.after {
            Some(a) => format!("after {a}"),
            None => "Tune only".to_string(),
        };
        self.report_event(
            Level::Info,
            Category::Sched,
            format!("Resumed {} ({how}, from {when})", job.name()),
            None,
        );
        self.tune_to_job(&job, at, r.after);
    }

    /// Apply `job`'s tuning as a Tune only job does (its action and mute
    /// are not used) and mark it as the tuning in effect.
    fn tune_to_job(&mut self, job: &Job, at: u64, after: Option<String>) {
        let tune = Job {
            action: JobAction::Tune,
            mute: false,
            ..job.clone()
        };
        self.start_job(&tune);
        if let Some(i) = self.radio.index_of(&job.vfo) {
            self.with_vfo(i, |s| s.mark_tuned(job.id, at, after));
        }
    }

    /// Remember the tuning just set as the one in effect.
    fn mark_tuned(&mut self, job_id: u64, since: u64, after: Option<String>) {
        let v = self.radio.active();
        self.sched_tuned = Some(SchedTuned {
            job_id,
            since,
            after,
            frequency_hz: v.frequency_hz,
            vfo_type: v.vfo_type.clone(),
        });
    }

    /// The scheduler's tuning in effect on the active VFO: set by it and
    /// the VFO still on it, with no job recording on it.
    pub fn sched_tuned(&self) -> Option<&SchedTuned> {
        self.sched_tuned_on(&self.radio.active().name)
    }

    /// The scheduler's tuning in effect on VFO `name` (spec 37.7: per VFO).
    pub fn sched_tuned_on(&self, name: &str) -> Option<&SchedTuned> {
        let v = self.radio.vfos().iter().find(|v| v.name == name)?;
        let t = if *name == self.radio.active().name {
            self.sched_tuned.as_ref()
        } else {
            self.parked.sched_tuned(name)
        }?;
        (self.schedule.scheduler.enabled
            && self.schedule.scheduler.current_on(name).is_none()
            && v.frequency_hz == t.frequency_hz
            && v.vfo_type == t.vfo_type)
            .then_some(t)
    }

    /// Whether job `idx` of the list shown is the tuning in effect on its
    /// VFO.
    pub fn sched_is_tuned(&self, idx: usize) -> bool {
        self.schedule.viewing_active()
            && self.schedule.jobs().get(idx).is_some_and(|j| {
                self.sched_tuned_on(&j.vfo)
                    .is_some_and(|t| t.job_id == j.id)
            })
    }

    /// One scheduler step at `now` (Unix seconds).
    pub fn schedule_tick(&mut self, now: u64) {
        self.now_secs = now;
        if self.schedule.take_resume() {
            self.sched_resume(now);
        }
        let inp = self.sched_inputs();
        // The center hold (spec 37.7): the centers the jobs would set, and
        // the VFOs as they are now, for the planner's fit test.
        let targets: Vec<(u64, Option<u64>)> = self
            .schedule
            .scheduler
            .jobs
            .iter()
            .map(|j| (j.id, self.sched_center_for(j)))
            .collect();
        let vfos: Vec<crate::vfo::model::Vfo> = self.radio.vfos().to_vec();
        let rate = self.display_span_hz();
        let held = |job: &Job, holders: &[crate::schedule::planner::Held]| -> Option<String> {
            let c = targets.iter().find(|(id, _)| *id == job.id)?.1?;
            holders.iter().find_map(|(lane, by)| {
                let (n, v) = vfos
                    .iter()
                    .enumerate()
                    .find(|(_, v)| sched_lane_of(v) == *lane)?;
                if v.in_span(c, rate) {
                    return None;
                }
                let name = &v.name;
                Some(match by {
                    Some(j) => format!("{j} on {} {name}", n + 1),
                    None => format!("a recording on {} {name}", n + 1),
                })
            })
        };
        let fx = self.schedule.scheduler.tick_with(&inp, &held);
        for e in fx {
            self.sched_apply(e, now);
        }
        self.sched_drop_own_vfos();
        // Once no job runs on a VFO, give it its own mute, recorder choice
        // and type back.
        for i in 0..self.radio.vfos().len() {
            let name = self.radio.vfos()[i].name.clone();
            if self.schedule.scheduler.current_on(&name).is_some() {
                continue;
            }
            self.with_vfo(i, |s| {
                if let Some(m) = s.sched_prev_muted.take() {
                    s.radio.set_muted(m);
                }
                if !s.radio.active().recording
                    && let Some(t) = s.sched_prev_rec.take()
                {
                    s.radio.set_rec_choice(t);
                }
                if !s.radio.active().recording
                    && let Some(t) = s.sched_prev_type.take()
                {
                    s.radio.set_type(&t);
                }
                if !s.radio.active().recording && std::mem::take(&mut s.sched_prev_disabled) {
                    s.radio.set_enabled(i, false);
                }
            });
        }
    }

    /// Apply one of the scheduler's effects at `now`.
    fn sched_apply(&mut self, e: Effect, now: u64) {
        match e {
            Effect::StartSource => self.run = RunState::Running,
            Effect::StopSource => self.run = RunState::Stopped,
            Effect::StartJob(job) => {
                use crate::report::model::{Category, Level, keys};
                self.report_count(keys::SCHED_RUNS, 1);
                let what = match job.action {
                    JobAction::Tune => "Tune only".to_string(),
                    JobAction::Off => "Turn off".to_string(),
                    JobAction::Record => {
                        let mut o = Vec::new();
                        if job.record_native {
                            o.push("Native");
                        }
                        if job.record_baseband {
                            o.push("Baseband");
                        }
                        format!("Record {}", o.join(" + "))
                    }
                };
                // A job with a VFO of its own makes it now (spec 37.7).
                if job.is_own() && self.radio.job_vfo(job.id).is_none() {
                    let t = job.resolve_tuning(&self.bookmarks.store);
                    if let Err(e) = self.radio.add_job_vfo(job.name(), job.id, t.frequency_hz) {
                        log::warn!("job {}: {e}", job.name());
                        return;
                    }
                    // Nobody may be at the radio: the log says it.
                    if self.run == RunState::Running && self.dsp_load > AppState::VFO_LOAD_WARN {
                        use crate::report::model::{Category, Level};
                        self.report_event(
                            Level::Warning,
                            Category::Sched,
                            format!(
                                "{}'s own VFO added at DSP load {:.0}%",
                                job.name(),
                                self.dsp_load * 100.0
                            ),
                            None,
                        );
                    }
                }
                let on = if self.radio.vfos().len() > 1 {
                    format!(" on {}", self.sched_vfo_label(&job.lane()))
                } else {
                    String::new()
                };
                self.report_event(
                    Level::Info,
                    Category::Sched,
                    format!(
                        "Started {}{on} ({what}, {})",
                        job.name(),
                        job.tuning.vfo_type
                    ),
                    None,
                );
                self.start_job(&job);
                if let Some(i) = self.sched_vfo_index(&job.lane()) {
                    self.with_vfo(i, |s| {
                        if job.records() {
                            s.sched_tuned = None;
                        } else {
                            s.mark_tuned(job.id, now, None);
                        }
                    });
                }
            }
            Effect::StopJob(action, vfo) => {
                if action == JobAction::Record
                    && let Some(i) = self.sched_vfo_index(&vfo)
                {
                    self.with_vfo(i, |s| s.radio.stop_recording());
                }
            }
            Effect::Then(job, after) => {
                use crate::report::model::{Category, Level};
                self.report_event(
                    Level::Info,
                    Category::Sched,
                    format!(
                        "Then {} (after {after}, {})",
                        job.name(),
                        job.tuning.vfo_type
                    ),
                    None,
                );
                self.tune_to_job(&job, now, Some(after));
            }
            Effect::TurnOff(job) => self.sched_turn_off(&job),
            Effect::Missed(job, why) => {
                use crate::report::model::{Category, Level};
                let on = self.sched_vfo_label(&job.lane());
                self.report_event(
                    Level::Warning,
                    Category::Sched,
                    format!("Missed {} on {on}: center held by {why}", job.name()),
                    None,
                );
            }
        }
    }

    /// F9 Run Now (spec 68.2): start the selected job, or the selected
    /// group's jobs that are on (in its order), at once, then tick.
    pub fn schedule_run_now(&mut self) {
        use crate::report::model::{Category, Level};
        use crate::schedule::module::SchedRow;
        if !self.schedule.viewing_active() {
            return self.show_notice("Run Now: only the active list's jobs run".into());
        }
        if !self.schedule.scheduler.enabled {
            return self.show_notice("Run Now: the scheduler is Off".into());
        }
        let (ids, what): (Vec<u64>, String) = match self.schedule.selected_row() {
            Some(SchedRow::Job(i, _)) => match self.schedule.jobs().get(i) {
                Some(j) => (vec![j.id], j.name().to_string()),
                None => return,
            },
            Some(SchedRow::Group(id)) => {
                let name = self
                    .schedule
                    .group(id)
                    .map_or(String::new(), |g| g.name.clone());
                let ids = self
                    .schedule
                    .jobs()
                    .iter()
                    .filter(|j| j.group == Some(id) && j.enabled)
                    .map(|j| j.id)
                    .collect();
                (ids, format!("group {name}"))
            }
            None => return,
        };
        let now = self.now_secs;
        let (fx, taken) = self.schedule.scheduler.run_now(&ids, now);
        if taken.is_empty() {
            return self.show_notice(format!(
                "Run Now: nothing in {what} can run (switched off, no length or type missing)"
            ));
        }
        self.report_event(
            Level::Info,
            Category::Sched,
            format!("Run Now: {what}"),
            None,
        );
        for e in fx {
            self.sched_apply(e, now);
        }
        self.schedule_tick(now);
    }

    /// A Turn off job fired (0.4.38): switch its VFO off, unless it records
    /// (the planner does not fire it then) or is off already.
    fn sched_turn_off(&mut self, job: &Job) {
        use crate::report::model::{Category, Level, keys};
        let Some(i) = self.sched_vfo_index(&job.lane()) else {
            return;
        };
        let v = &self.radio.vfos()[i];
        if !v.enabled || v.recording {
            return;
        }
        self.report_count(keys::SCHED_RUNS, 1);
        let on = self.sched_vfo_label(&job.lane());
        self.radio.set_enabled(i, false);
        self.report_event(
            Level::Info,
            Category::Sched,
            format!("Turned off {on}"),
            None,
        );
    }

    /// Start `job` on its VFO: the center as the job wants it (spec 37.7),
    /// then its VFO tuned to the bookmark (type, settings, frequency), the
    /// job's mute, and recording for a Record job.
    fn start_job(&mut self, job: &Job) {
        let Some(i) = self.sched_vfo_index(&job.lane()) else {
            return;
        };
        if self.global_editing {
            self.global_editing = false;
            self.center_freq.cancel();
        }
        if let Some(center) = self.sched_center_for(job) {
            let old = self.center_hz();
            self.center_freq = FreqEntry::new(center);
            let rate = self.display_span_hz();
            self.radio.center_moved(old, center, rate);
        }
        self.with_vfo(i, |s| s.start_job_on_vfo(job));
    }

    /// Tune the active VFO (the job's, lent by `with_vfo`) to the job's
    /// bookmark, apply the job's mute, and start recording for a Record
    /// job.
    fn start_job_on_vfo(&mut self, job: &Job) {
        let t = job.resolve_tuning(&self.bookmarks.store);
        // A disabled VFO is enabled for the run (spec 37.7): a Record job
        // disables it again when it ends, a Tune only job has no end.
        let i = self.radio.active_index();
        if !self.radio.active().enabled {
            self.radio.set_enabled(i, true);
            self.sched_prev_disabled = job.records();
        }
        // The bookmark's type for the run (spec 13.8): the VFO's own type is
        // restored when no job runs any more.
        if self.radio.active().vfo_type != t.vfo_type {
            self.sched_prev_type
                .get_or_insert(self.radio.active().vfo_type.clone());
        }
        if !self.radio.apply_type_settings(&t.vfo_type, &t.settings) {
            log::warn!("job {}: cannot apply type {}", job.name(), t.vfo_type);
        }
        let (lo, hi) = self.freq_band();
        let hz = t.frequency_hz.clamp(lo, hi);
        self.radio.active_mut_freq(hz);
        // Back-to-back jobs: keep the mute and type from before the first.
        if job.mute {
            self.sched_prev_muted
                .get_or_insert(self.radio.active().muted);
            self.radio.set_muted(true);
        } else if let Some(m) = self.sched_prev_muted.take() {
            self.radio.set_muted(m);
        }
        match job.action {
            // A type that always records its native output (DSC) has nothing
            // more to record without the baseband: the job only holds the
            // tuning for its window (spec 14.7).
            JobAction::Record
                if !job.record_baseband
                    && crate::vfo::types::usable(&t.vfo_type)
                        .is_some_and(|ty| ty.native_always_on()) => {}
            JobAction::Record => {
                let prev = self
                    .radio
                    .start_recording_as(job.record_native, job.record_baseband);
                self.sched_prev_rec.get_or_insert(prev);
                // the job's folder for this run (spec 57)
                self.radio.set_job_rec_dir(&job.rec_dir);
                self.rec_error = None;
            }
            // Never started as a job: the planner turns the VFO off.
            JobAction::Off => {}
            JobAction::Tune => {
                // Tune only has no end (spec 14.7): its type is not restored.
                self.sched_prev_type = None;
                if !self.radio.active().recording
                    && let Some(t) = self.sched_prev_rec.take()
                {
                    self.radio.set_rec_choice(t);
                }
            }
        }
        // A job's own VFO goes when the job ends: nothing to restore.
        if self.radio.active().job.is_some() {
            self.sched_prev_rec = None;
            self.sched_prev_type = None;
            self.sched_prev_muted = None;
            self.sched_prev_disabled = false;
        }
    }

    // ── Module requests and the editor ───────────────────────────────────

    /// Carry out a request from the Schedule module.
    pub fn schedule_request(&mut self, req: SchedRequest) {
        match req {
            SchedRequest::None => {}
            SchedRequest::OpenPage => self.open_page(crate::ui::page::WorkOwner::Schedule),
            SchedRequest::Add | SchedRequest::AddTo(_) => {
                let mut ed = ScheduleEditor::new_add(self.schedule.local_time, self.utc_offset_min);
                ed.after_jobs = self.sched_after_jobs(&[]);
                ed.groups = self.schedule.groups().to_vec();
                if let SchedRequest::AddTo(g) = req {
                    ed.set_group(Some(g));
                }
                // a new job takes the active VFO (spec 37.7)
                ed.vfo = self.radio.active().name.clone();
                ed.vfos = self.sched_vfo_choices();
                self.sched_editor = Some(ed);
                self.sched_refresh_default_dir();
                // A bookmark is required: offer the picker at once.
                self.open_sched_bookmark_picker();
            }
            SchedRequest::Edit(i) => {
                if let Some(job) = self.schedule.jobs().get(i) {
                    let mut ed = ScheduleEditor::new_edit(
                        i,
                        job,
                        self.schedule.local_time,
                        self.utc_offset_min,
                    );
                    ed.after_jobs = self.sched_after_jobs(&[job.id]);
                    ed.groups = self.schedule.groups().to_vec();
                    ed.vfos = self.sched_vfo_choices();
                    self.sched_editor = Some(ed);
                    self.sched_refresh_default_dir();
                }
            }
            SchedRequest::Move(i) => {
                if let Some(job) = self.schedule.jobs().get(i) {
                    let title = format!("Move \"{}\" to list", job.name());
                    let cur = self.schedule.view_list();
                    self.popup = Some(ListPopup::new(title, self.schedule.list_names(), cur));
                    self.popup_target = Some(PopupTarget::MoveJob(i));
                }
            }
            SchedRequest::PickList => {
                let cur = self.schedule.view_list();
                self.popup = Some(ListPopup::new(
                    "Schedule list",
                    self.schedule.list_names(),
                    cur,
                ));
                self.popup_target = Some(PopupTarget::ScheduleList);
            }
            SchedRequest::NewList => {
                let name = self.schedule.unique_list_name("New List");
                self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                    "New schedule list",
                    name,
                ));
                self.prompt_target = Some(crate::app::PromptTarget::NewSchedList);
            }
            SchedRequest::RenameList => {
                let name = self.schedule.view_name().to_string();
                self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                    "Rename schedule list",
                    name,
                ));
                self.prompt_target = Some(crate::app::PromptTarget::RenameSchedList);
            }
            SchedRequest::DeleteList => {
                if self.schedule.viewing_active() {
                    self.show_notice("The active list cannot be deleted".to_string());
                } else {
                    let title = format!(
                        "Delete schedule list \"{}\" ({} jobs)?",
                        self.schedule.view_name(),
                        self.schedule.jobs().len()
                    );
                    self.popup = Some(ListPopup::new(
                        title,
                        vec!["Cancel".to_string(), "Delete".to_string()],
                        0,
                    ));
                    self.popup_target = Some(PopupTarget::ConfirmDeleteSchedList);
                }
            }
            SchedRequest::Activate => {
                if self.schedule.viewing_active() {
                } else if let Some(id) = self.schedule.scheduler.current_job() {
                    // A job records now: switching ends it.
                    let name = self
                        .schedule
                        .scheduler
                        .jobs
                        .iter()
                        .find(|j| j.id == id)
                        .map_or(String::new(), |j| j.name().to_string());
                    let title = format!(
                        "Activate \"{}\"? \"{name}\" stops recording",
                        self.schedule.view_name()
                    );
                    self.popup = Some(ListPopup::new(
                        title,
                        vec!["Cancel".to_string(), "Activate".to_string()],
                        0,
                    ));
                    self.popup_target = Some(PopupTarget::ConfirmActivate);
                } else {
                    self.schedule.activate_view();
                }
            }
            SchedRequest::Copy(i) => {
                // The editor on a copy: Apply adds it as a new job.
                if let Some(job) = self.schedule.jobs().get(i) {
                    let mut ed = ScheduleEditor::new_edit(
                        i,
                        job,
                        self.schedule.local_time,
                        self.utc_offset_min,
                    );
                    ed.original = None;
                    ed.title = "Copy scheduled job".to_string();
                    ed.after_jobs = self.sched_after_jobs(&[]);
                    ed.groups = self.schedule.groups().to_vec();
                    ed.vfos = self.sched_vfo_choices();
                    // a copy is often for another VFO: start on its row
                    if ed.vfos.len() > 1 {
                        ed.select_field(crate::schedule::editor::SchedEditorField::Vfo);
                    }
                    self.sched_editor = Some(ed);
                }
            }
            SchedRequest::Remove(i) => {
                if let Some(job) = self.schedule.jobs().get(i) {
                    let title = format!("Remove scheduled \"{}\"?", job.name());
                    self.popup = Some(ListPopup::new(
                        title,
                        vec!["Cancel".to_string(), "Remove".to_string()],
                        0,
                    ));
                    self.popup_target = Some(PopupTarget::ConfirmRemoveJob(i));
                }
            }
            SchedRequest::AddGroup => {
                let mut ed = GroupEditor::new_add(self.schedule.local_time, self.utc_offset_min);
                ed.after_jobs = self.sched_after_jobs(&[]);
                self.sched_editor = None;
                self.sched_group_editor = Some(ed);
            }
            SchedRequest::EditGroup(id) => self.open_group_editor(id),
            SchedRequest::RemoveGroup(id) => {
                if let Some(g) = self.schedule.group(id) {
                    let n = self.schedule.members(id).len();
                    let title = format!("Remove group \"{}\"?", g.name);
                    let jobs = if n == 1 { "job" } else { "jobs" };
                    self.popup = Some(ListPopup::new(
                        title,
                        vec![
                            "Ungroup: its jobs stay, with its times".to_string(),
                            format!("Delete the group and its {n} {jobs}"),
                            "Cancel".to_string(),
                        ],
                        0,
                    ));
                    self.popup_target = Some(PopupTarget::ConfirmRemoveGroup(id));
                }
            }
            SchedRequest::MoveGroup(id) => {
                if let Some(g) = self.schedule.group(id) {
                    let title = format!("Move group \"{}\" to list", g.name);
                    let cur = self.schedule.view_list();
                    self.popup = Some(ListPopup::new(title, self.schedule.list_names(), cur));
                    self.popup_target = Some(PopupTarget::MoveGroup(id));
                }
            }
        }
    }

    /// Open the group editor on group `id` of the list shown.
    pub(crate) fn open_group_editor(&mut self, id: u64) {
        let Some(g) = self.schedule.group(id).cloned() else {
            return;
        };
        let members: Vec<Member> = self
            .schedule
            .members(id)
            .into_iter()
            .map(|i| self.sched_member(&self.schedule.jobs()[i]))
            .collect();
        let mut exclude: Vec<u64> = members.iter().map(|m| m.id).collect();
        exclude.push(id);
        let mut ed =
            GroupEditor::new_edit(&g, members, self.schedule.local_time, self.utc_offset_min);
        ed.after_jobs = self.sched_after_jobs(&exclude);
        self.sched_editor = None;
        self.sched_group_editor = Some(ed);
    }

    /// A job as the group editor lists it: `T NAVTEX 518 on 2 Nav`.
    fn sched_member(&self, j: &Job) -> Member {
        let khz = if j.turns_off() {
            String::new()
        } else {
            format!(
                " {}",
                crate::ui::bookmark_view::khz_label(
                    j.resolve_tuning(&self.bookmarks.store).frequency_hz
                )
            )
        };
        let off = if j.enabled { "" } else { " (off)" };
        Member {
            id: j.id,
            label: format!(
                "{:<2} {}{khz} on {}{off}",
                j.kind_label(),
                j.name(),
                self.sched_job_vfo_label(j)
            ),
            records: j.records(),
        }
    }

    /// Act on a group editor outcome (spec 64).
    pub fn sched_group_outcome(&mut self, outcome: GroupOutcome) {
        match outcome {
            GroupOutcome::Open => {}
            GroupOutcome::Cancel => self.sched_group_editor = None,
            GroupOutcome::PickThen => {
                let Some(ed) = &self.sched_group_editor else {
                    return;
                };
                let opts = ed.after_options();
                let cur = opts.iter().position(|a| *a == ed.after).unwrap_or(0);
                let items = opts.iter().map(|a| ed.after_option_label(*a)).collect();
                self.popup = Some(ListPopup::new("Then, when the group ends", items, cur));
                self.popup_target = Some(PopupTarget::GroupThen);
            }
            GroupOutcome::AddJob => {
                let Some(ed) = &self.sched_group_editor else {
                    return;
                };
                let taken = ed.member_ids();
                let free: Vec<&Job> = self
                    .schedule
                    .jobs()
                    .iter()
                    .filter(|j| j.group.is_none() && !taken.contains(&j.id))
                    .collect();
                if free.is_empty() {
                    if let Some(ed) = &mut self.sched_group_editor {
                        ed.error = Some("No job outside a group in this list".to_string());
                    }
                    return;
                }
                let items = free
                    .iter()
                    .map(|j| {
                        let w = if self.schedule.local_time {
                            j.window.shifted(self.utc_offset_min)
                        } else {
                            j.window
                        };
                        format!("{} {}", j.time_label(&w), self.sched_member(j).label)
                    })
                    .collect();
                self.sched_group_pick = free.iter().map(|j| j.id).collect();
                self.popup = Some(ListPopup::new(
                    "Add which job? (its times become the group's)",
                    items,
                    0,
                ));
                self.popup_target = Some(PopupTarget::GroupAddJob);
            }
            GroupOutcome::Apply | GroupOutcome::CreateJob => {
                let Some(id) = self.sched_group_save() else {
                    return;
                };
                if outcome == GroupOutcome::CreateJob {
                    // The job editor with the group chosen; then back here.
                    self.sched_return_group = Some(id);
                    self.schedule_request(SchedRequest::AddTo(id));
                }
            }
        }
    }

    /// Validate and save the group editor's group (closing the editor);
    /// its id, or None with the error shown.
    fn sched_group_save(&mut self) -> Option<u64> {
        let ed = self.sched_group_editor.as_ref()?;
        let checked = ed.build().and_then(|g| {
            if self.schedule.group_name_taken(&g.name, ed.original) {
                Err(format!("\"{}\" is already a group of this list", g.name))
            } else {
                Ok(g)
            }
        });
        match checked {
            Ok(g) => {
                let (original, members) = (ed.original, ed.member_ids());
                let id = self.schedule.save_group(original, g, &members);
                self.sched_group_editor = None;
                Some(id)
            }
            Err(e) => {
                if let Some(ed) = &mut self.sched_group_editor {
                    ed.error = Some(e);
                }
                None
            }
        }
    }

    /// The group picked in `[Add job…]` (index into `sched_group_pick`).
    pub(crate) fn sched_group_add_confirm(&mut self, idx: usize) {
        let Some(&id) = self.sched_group_pick.get(idx) else {
            return;
        };
        let Some(m) = self
            .schedule
            .jobs()
            .iter()
            .find(|j| j.id == id)
            .map(|j| self.sched_member(j))
        else {
            return;
        };
        if let Some(ed) = &mut self.sched_group_editor {
            ed.add_member(m);
            ed.error = None;
        }
    }

    /// `[Convert to group]` in the job editor: save the job as Apply does,
    /// then make a group of it alone, with its times, repeat and Then,
    /// named after it (made unique), and open the group's editor to name
    /// it.
    fn sched_convert_to_group(&mut self) {
        let Some(ed) = &self.sched_editor else {
            return;
        };
        let checked = ed.build().and_then(|job| {
            let warn = self.sched_check(&job, ed.original)?;
            Ok((job, warn))
        });
        let (job, warn) = match checked {
            Ok(v) => v,
            Err(e) => {
                if let Some(ed) = &mut self.sched_editor {
                    ed.error = Some(e);
                }
                return;
            }
        };
        let original = ed.original;
        let base = job.name().to_string();
        let name = (1..)
            .map(|n| match n {
                1 => base.clone(),
                n => format!("{base} {n}"),
            })
            .find(|n| !self.schedule.group_name_taken(n, None))
            .unwrap_or_default();
        let group = crate::schedule::group::Group {
            name,
            window: job.window,
            has_end: job.action == crate::schedule::job::JobAction::Record,
            repeat: job.repeat,
            after: job.after,
            ..crate::schedule::group::Group::default()
        };
        self.schedule.save_job(original, job);
        let Some(id) = self.schedule.selected_job().map(|j| j.id) else {
            return;
        };
        let gid = self.schedule.save_group(None, group, &[id]);
        self.sched_editor = None;
        self.sched_return_group = None;
        self.open_group_editor(gid);
        if let Some(w) = warn {
            self.show_notice(w);
        }
    }

    /// The job editor closed: back to the group editor it was opened from
    /// (`[Create job…]`).
    fn sched_back_to_group(&mut self) {
        if let Some(id) = self.sched_return_group.take() {
            self.open_group_editor(id);
        }
    }

    /// The jobs and groups a "Then" may name: the list shown's, but
    /// `exclude` (the job or group edited, a group's jobs), as "1400 DSC 4"
    /// or "▣ 0600 NAVTEX watch" in the module's clock.
    fn sched_after_jobs(&self, exclude: &[u64]) -> Vec<(u64, String)> {
        let shown = |w: crate::schedule::window::Window| {
            if self.schedule.local_time {
                w.shifted(self.utc_offset_min)
            } else {
                w
            }
        };
        let mut v: Vec<(u64, String)> = self
            .schedule
            .jobs()
            .iter()
            .filter(|j| !exclude.contains(&j.id) && !j.turns_off())
            .map(|j| {
                (
                    j.id,
                    format!("{} {}", j.time_label(&shown(j.window)), j.name()),
                )
            })
            .collect();
        v.extend(
            self.schedule
                .groups()
                .iter()
                .filter(|g| !exclude.contains(&g.id))
                .map(|g| {
                    (
                        g.id,
                        format!("▣ {} {}", g.time_label(&shown(g.window)), g.name),
                    )
                }),
        );
        v
    }

    /// Open the bookmark picker for the schedule editor on one list (0.4.42):
    /// the list of the editor's bookmark, else the Bookmarks module's list,
    /// else the first with bookmarks.
    pub fn open_sched_bookmark_picker(&mut self) {
        let Some(ed) = &mut self.sched_editor else {
            return;
        };
        let store = &self.bookmarks.store;
        if store.lists.iter().all(|l| l.bookmarks.is_empty()) {
            ed.error = Some("No bookmarks: add one in Bookmarks first".to_string());
            return;
        }
        let l = ed
            .bookmark
            .as_ref()
            .and_then(|r| store.list_index(&r.list))
            .or(self.bookmarks.list_index())
            .filter(|&l| !store.lists[l].bookmarks.is_empty())
            .or_else(|| store.lists.iter().position(|l| !l.bookmarks.is_empty()))
            .unwrap_or(0);
        self.open_sched_bookmarks_of(l);
    }

    /// The bookmark picker on list `l`: with several lists a `List:` row
    /// first (ENTER chooses another list, Left / Right step through them),
    /// then the list's bookmarks "Name (kHz)", the editor's current one (or
    /// the one selected in the Bookmarks module) highlighted.
    pub fn open_sched_bookmarks_of(&mut self, l: usize) {
        let store = &self.bookmarks.store;
        let Some(list) = store.lists.get(l) else {
            return;
        };
        let mut pick = Vec::new();
        let mut items = Vec::new();
        if store.lists.len() > 1 {
            pick.push(None);
            items.push(format!("◂ List: {} ▸", list.name));
        }
        let first = pick.len();
        for (i, b) in list.bookmarks.iter().enumerate() {
            pick.push(Some((l, i)));
            items.push(format!(
                "{} ({} kHz)",
                b.name,
                crate::ui::bookmark_view::khz_label(b.frequency_hz)
            ));
        }
        if list.bookmarks.is_empty() {
            pick.push(None);
            items.push("(no bookmarks in this list)".to_string());
        }
        let current = self
            .sched_editor
            .as_ref()
            .and_then(|ed| ed.bookmark.as_ref())
            .filter(|r| r.list == list.name)
            .and_then(|r| list.bookmarks.iter().position(|b| b.name == r.name))
            .or_else(|| {
                (self.bookmarks.list_index() == Some(l))
                    .then(|| self.bookmarks.selected())
                    .flatten()
            });
        self.popup = Some(ListPopup::new(
            "Which bookmark?",
            items,
            first + current.unwrap_or(0),
        ));
        self.popup_target = Some(PopupTarget::ScheduleBookmark);
        self.sched_pick = pick;
        self.sched_pick_list = l;
    }

    /// The picker confirmed row `idx`: fill the editor from that bookmark;
    /// the `List:` row asks for another list, an empty list's line keeps
    /// the picker open.
    pub(crate) fn sched_pick_confirm(&mut self, idx: usize) {
        let Some(&pick) = self.sched_pick.get(idx) else {
            return;
        };
        let Some((l, i)) = pick else {
            let store = &self.bookmarks.store;
            if idx == 0 && store.lists.len() > 1 {
                let names = store
                    .lists
                    .iter()
                    .map(|l| format!("{} ({})", l.name, l.bookmarks.len()))
                    .collect();
                self.popup = Some(ListPopup::new("Which list?", names, self.sched_pick_list));
                self.popup_target = Some(PopupTarget::ScheduleBookmarkList);
            } else {
                self.open_sched_bookmarks_of(self.sched_pick_list);
            }
            return;
        };
        let store = &self.bookmarks.store;
        if let (Some(ed), Some(list)) = (&mut self.sched_editor, store.lists.get(l))
            && let Some(b) = list.bookmarks.get(i)
        {
            // A bookmark of a type this build lacks cannot be scheduled
            // (spec 13.7): it would never fire.
            if b.type_def().is_none() {
                ed.error = Some(format!(
                    "{} is a {} bookmark: not in this build",
                    b.name, b.vfo_type
                ));
                return;
            }
            ed.set_bookmark(&list.name, b);
        }
        self.sched_refresh_default_dir();
    }

    /// The folder a job in the editor records to when its own is empty:
    /// the folder of its bookmark's type (spec 57).
    pub fn sched_default_rec_dir(&self) -> String {
        match &self.sched_editor {
            Some(ed) if !ed.tuning.vfo_type.is_empty() => {
                self.rec_dir_of(&ed.tuning.vfo_type).to_string()
            }
            _ => self.rec_dir.clone(),
        }
    }

    /// Show the editor's fallback folder (after it opens or its bookmark
    /// changes).
    fn sched_refresh_default_dir(&mut self) {
        let d = self.sched_default_rec_dir();
        if let Some(ed) = &mut self.sched_editor {
            ed.default_rec_dir = d;
        }
    }

    /// Act on an editor outcome.
    pub fn sched_editor_outcome(&mut self, outcome: SchedEditorOutcome) {
        match outcome {
            SchedEditorOutcome::Open => {}
            SchedEditorOutcome::Cancel => {
                self.sched_editor = None;
                self.sched_back_to_group();
            }
            SchedEditorOutcome::PickGroup => {
                let Some(ed) = &self.sched_editor else {
                    return;
                };
                let opts = ed.group_options();
                let cur = opts.iter().position(|g| *g == ed.group).unwrap_or(0);
                let mut items: Vec<String> =
                    opts.iter().map(|g| ed.group_option_label(*g)).collect();
                if ed.can_convert() {
                    items.push("Convert to a new group…".to_string());
                }
                self.popup = Some(ListPopup::new("In group", items, cur));
                self.popup_target = Some(PopupTarget::ScheduleGroup);
            }
            SchedEditorOutcome::PickBookmark => self.open_sched_bookmark_picker(),
            SchedEditorOutcome::PickThen => {
                let Some(ed) = &self.sched_editor else {
                    return;
                };
                let opts = ed.after_options();
                let cur = opts.iter().position(|a| *a == ed.after).unwrap_or(0);
                let items = opts.iter().map(|a| ed.after_option_label(*a)).collect();
                self.popup = Some(ListPopup::new("Then, when it ends", items, cur));
                self.popup_target = Some(PopupTarget::ScheduleThen);
            }
            SchedEditorOutcome::PickFolder => {
                let Some(ed) = &self.sched_editor else {
                    return;
                };
                self.prompt = Some(crate::ui::prompt::TextPrompt::new(
                    "This job's recordings folder (empty: the VFO's)".to_string(),
                    ed.rec_dir.clone(),
                ));
                self.prompt_target = Some(crate::app::PromptTarget::SchedRecDir);
            }
            SchedEditorOutcome::PickVfo => {
                let Some(ed) = &self.sched_editor else {
                    return;
                };
                let names = ed.vfo_options();
                let cur = names.iter().position(|n| *n == ed.vfo).unwrap_or(0);
                let mut items: Vec<String> = ed
                    .vfos
                    .iter()
                    .enumerate()
                    .map(|(i, (n, t))| format!("{} {n} ({t})", i + 1))
                    .collect();
                if names.len() > items.len() {
                    items.push(format!("{OWN}: a VFO of its own for the run"));
                }
                self.popup = Some(ListPopup::new("Run it on VFO", items, cur));
                self.popup_target = Some(PopupTarget::ScheduleVfo);
            }
            SchedEditorOutcome::Fit => {
                let fit = self.sched_editor.as_ref().map(|ed| self.sched_fit(ed));
                let Some(ed) = &mut self.sched_editor else {
                    return;
                };
                match fit {
                    Some(Ok((hz, left_out))) => {
                        ed.set_center_hz(Some(hz));
                        ed.error = (!left_out.is_empty()).then(|| {
                            format!("Fit this job alone: {} left out", left_out.join(", "))
                        });
                    }
                    Some(Err(e)) => ed.error = Some(e),
                    None => {}
                }
            }
            SchedEditorOutcome::ToGroup => self.sched_convert_to_group(),
            SchedEditorOutcome::Apply => {
                let Some(ed) = &self.sched_editor else {
                    return;
                };
                let checked = ed.build().and_then(|job| {
                    let warn = self.sched_check(&job, ed.original)?;
                    Ok((job, warn))
                });
                match checked {
                    Ok((job, warn)) => {
                        let original = ed.original;
                        self.schedule.save_job(original, job);
                        self.sched_editor = None;
                        self.sched_back_to_group();
                        if let Some(w) = warn {
                            self.show_notice(w);
                        }
                    }
                    Err(e) => {
                        if let Some(ed) = &mut self.sched_editor {
                            ed.error = Some(e);
                        }
                    }
                }
            }
        }
    }

    // ── VFOs and the center in the editor (1.0.0, spec 37.7) ─────────────

    /// The VFOs a job may run on: (name, type label), in panel order.
    fn sched_vfo_choices(&self) -> Vec<(String, String)> {
        self.radio
            .vfos()
            .iter()
            .map(|v| (v.name.clone(), v.vfo_type.clone()))
            .collect()
    }

    /// The enabled Record jobs of the active list on other VFOs whose
    /// windows overlap `job`'s (not `job` itself, `original` in the list
    /// shown).
    fn sched_overlapping(&self, job: &Job, original: Option<usize>) -> Vec<Job> {
        if !job.records() {
            return Vec::new();
        }
        let own = original
            .and_then(|i| self.schedule.jobs().get(i))
            .map(|j| j.id);
        self.schedule
            .jobs()
            .iter()
            .filter(|o| Some(o.id) != own && o.lane() != job.lane())
            .filter(|o| self.schedule.fires(o) && o.records() && o.window.overlaps(&job.window))
            .cloned()
            .collect()
    }

    /// The Tune only watches on other VFOs in effect when `job` next
    /// starts (spec 37.7): per lane with no Record job overlapping `job`,
    /// the Tune only job that fired last before that start (within a
    /// week). They hold nothing, but `[Fit]` takes them in and the editor
    /// and the page say when `job` moves them out of span.
    fn sched_watches(&self, job: &Job, original: Option<usize>) -> Vec<Job> {
        let now = self.now_secs;
        let Some(at) = job
            .fire_window()
            .occurrence_at(now)
            .or_else(|| job.fire_window().next_start_after(now))
        else {
            return Vec::new();
        };
        let own = original
            .and_then(|i| self.schedule.jobs().get(i))
            .map(|j| j.id);
        let records = self.sched_overlapping(job, original);
        let mut best: Vec<(String, u64, &Job)> = Vec::new();
        if job.turns_off() {
            return Vec::new();
        }
        for o in self.schedule.jobs() {
            let lane = o.lane();
            if Some(o.id) == own
                || lane == job.lane()
                || !self.schedule.fires(o)
                || !o.tunes()
                || records.iter().any(|r| r.lane() == lane)
            {
                continue;
            }
            let Some(t) = o.fire_window().last_start_at_or_before(at) else {
                continue;
            };
            if at - t > 7 * 86_400 {
                continue;
            }
            match best.iter_mut().find(|(l, ..)| *l == lane) {
                Some(b) if b.1 < t => *b = (lane, t, o),
                Some(_) => {}
                None => best.push((lane, t, o)),
            }
        }
        best.into_iter().map(|(.., o)| o.clone()).collect()
    }

    /// `moves 2 DSC 8M out of span`: the watches `job` pushes out of span
    /// ("" when none).
    pub fn sched_moves_words(&self, job: &Job, original: Option<usize>) -> String {
        let rate = self.display_span_hz();
        let c = self.sched_center_of(job);
        let out: Vec<String> = self
            .sched_watches(job, original)
            .iter()
            .filter(|o| {
                !o.resolve_tuning(&self.bookmarks.store)
                    .as_vfo()
                    .in_span(c, rate)
            })
            .map(|o| self.sched_vfo_label(&o.lane()))
            .collect();
        if out.is_empty() {
            String::new()
        } else {
            format!("moves {} out of span", out.join(", "))
        }
    }

    /// The center `job` runs at: its wanted center, else the current one.
    fn sched_center_of(&self, job: &Job) -> u64 {
        self.sched_center_for(job)
            .unwrap_or_else(|| self.center_hz())
    }

    /// `[Fit]`: a center for this job and the overlapping jobs on other
    /// VFOs (spec 37.7), and the jobs left out when they cannot all fit.
    fn sched_fit(
        &self,
        ed: &crate::schedule::editor::ScheduleEditor,
    ) -> Result<(u64, Vec<String>), String> {
        if ed.bookmark.is_none() {
            return Err("Choose a bookmark".into());
        }
        let mut probe = ed.clone();
        probe.center = false;
        let job = probe.build()?;
        let range = |t: &crate::schedule::job::Tuning| {
            let v = t.as_vfo();
            let (a, b) = v.channel_extent();
            (v.frequency_hz as f64 + a, v.frequency_hz as f64 + b)
        };
        let mut overlapping = self.sched_overlapping(&job, ed.original);
        overlapping.extend(self.sched_watches(&job, ed.original));
        let others: Vec<(String, (f64, f64))> = overlapping
            .iter()
            .map(|o| {
                let t = o.resolve_tuning(&self.bookmarks.store);
                (
                    format!("{} on {}", o.name(), self.sched_vfo_label(&o.lane())),
                    range(&t),
                )
            })
            .collect();
        let own = range(&job.resolve_tuning(&self.bookmarks.store));
        let usable = 2.0 * crate::vfo::model::SPAN_USE * self.display_span_hz();
        let mut ranges = vec![own];
        ranges.extend(others.iter().map(|(_, r)| *r));
        let lo = ranges.iter().map(|r| r.0).fold(f64::MAX, f64::min);
        let hi = ranges.iter().map(|r| r.1).fold(f64::MIN, f64::max);
        let (ranges, left_out) = if hi - lo <= usable {
            (ranges, Vec::new())
        } else {
            (vec![own], others.into_iter().map(|(n, _)| n).collect())
        };
        Ok((fit_center(&ranges, usable), left_out))
    }

    /// Whether a job may be saved (spec 37.7): Err refuses it, Ok(Some)
    /// saves it with a warning.
    fn sched_check(&self, job: &Job, original: Option<usize>) -> Result<Option<String>, String> {
        if job.turns_off() {
            return Ok(None);
        }
        let rate = self.display_span_hz();
        let t = job.resolve_tuning(&self.bookmarks.store);
        if let Some(c) = job.center_hz.filter(|_| job.center)
            && !t.as_vfo().in_span(c, rate)
        {
            return Err(format!(
                "{} does not fit the span at {} Hz",
                job.name(),
                crate::schedule::editor::hz_grouped(c)
            ));
        }
        let others = self.sched_overlapping(job, original);
        if job.record_baseband
            && let Some(o) = others.iter().find(|o| o.record_baseband)
        {
            return Err(format!(
                "Baseband already recorded by {} on {}",
                o.name(),
                self.sched_vfo_label(&o.lane())
            ));
        }
        let c = self.sched_center_of(job);
        let out: Vec<String> = others
            .iter()
            .filter(|o| {
                !o.resolve_tuning(&self.bookmarks.store)
                    .as_vfo()
                    .in_span(c, rate)
            })
            .map(|o| format!("{} on {}", o.name(), self.sched_vfo_label(&o.lane())))
            .collect();
        Ok((!out.is_empty())
            .then(|| format!("! Saved, but out of span while it runs: {}", out.join(", "))))
    }

    /// `!` on job `idx` of the list shown: it overlaps another job on its
    /// VFO, or its center would put an overlapping job on another VFO out
    /// of span (spec 37.7).
    pub fn sched_clash(&self, idx: usize) -> bool {
        if !self.schedule.viewing_active() {
            return false;
        }
        if self.schedule.scheduler.conflicts(idx) {
            return true;
        }
        let Some(job) = self
            .schedule
            .jobs()
            .get(idx)
            .filter(|j| self.schedule.fires(j))
        else {
            return false;
        };
        let rate = self.display_span_hz();
        let c = self.sched_center_of(job);
        self.sched_overlapping(job, Some(idx)).iter().any(|o| {
            !o.resolve_tuning(&self.bookmarks.store)
                .as_vfo()
                .in_span(c, rate)
        })
    }

    /// Job `idx`'s conflicts in words: `! overlaps 0615 X on this VFO;
    /// NAVTEX on 1 Master out of span` ("" without any).
    pub fn sched_clash_words(&self, idx: usize) -> String {
        if !self.sched_clash(idx) {
            return String::new();
        }
        let jobs = self.schedule.jobs();
        let job = &jobs[idx];
        let mut parts: Vec<String> = jobs
            .iter()
            .enumerate()
            .filter(|(i, o)| {
                *i != idx
                    && o.lane() == job.lane()
                    && self.schedule.fires(o)
                    && o.records()
                    && job.records()
                    && o.window.overlaps(&job.window)
            })
            .map(|(_, o)| format!("overlaps {} on this VFO", o.name()))
            .collect();
        let rate = self.display_span_hz();
        let c = self.sched_center_of(job);
        for o in self.sched_overlapping(job, Some(idx)) {
            if !o
                .resolve_tuning(&self.bookmarks.store)
                .as_vfo()
                .in_span(c, rate)
            {
                parts.push(format!(
                    "{} on {} out of span",
                    o.name(),
                    self.sched_vfo_label(&o.lane())
                ));
            }
        }
        format!("! {}", parts.join("; "))
    }

    /// The editor's `Span:` line: for each other VFO with a job overlapping
    /// this one, whether it stays in span at this job's center.
    pub fn sched_editor_span(&self) -> String {
        let Some(ed) = &self.sched_editor else {
            return String::new();
        };
        if ed.bookmark.is_none() {
            return String::new();
        }
        let Ok(job) = ed.build() else {
            return String::new();
        };
        if job.turns_off() {
            return String::new();
        }
        let rate = self.display_span_hz();
        let c = self.sched_center_of(&job);
        let mut parts = Vec::new();
        let own = job.resolve_tuning(&self.bookmarks.store);
        if !own.as_vfo().in_span(c, rate) {
            parts.push("this channel out of span".to_string());
        }
        for o in self.sched_overlapping(&job, ed.original) {
            let t = o.resolve_tuning(&self.bookmarks.store);
            let label = self.sched_vfo_label(&o.lane());
            parts.push(if t.as_vfo().in_span(c, rate) {
                format!("{label} ok")
            } else {
                format!(
                    "{label} {} out of span",
                    crate::ui::bookmark_view::khz_label(t.frequency_hz)
                )
            });
        }
        for o in self.sched_watches(&job, ed.original) {
            let t = o.resolve_tuning(&self.bookmarks.store);
            let label = self.sched_vfo_label(&o.lane());
            parts.push(if t.as_vfo().in_span(c, rate) {
                format!("{label} ok")
            } else {
                format!("moves {label} out of span")
            });
        }
        if parts.is_empty() {
            return if job.records() {
                "no other VFO records then".to_string()
            } else {
                String::new()
            };
        }
        parts.join("; ")
    }

    // ── Display text ─────────────────────────────────────────────────────

    /// "Tue 06:00 UTC" (or local) for a Unix second, in the module's clock.
    pub fn sched_when(&self, secs: u64) -> String {
        let (secs, zone) = if self.schedule.local_time {
            (
                (secs as i64 + i64::from(self.utc_offset_min) * 60).max(0) as u64,
                "local",
            )
        } else {
            (secs, "UTC")
        };
        let day = crate::bookmarks::model::DAY_LABELS[weekday_of_day(secs / 86_400)];
        let sod = secs % 86_400;
        format!("{day} {:02}:{:02} {zone}", sod / 3600, sod / 60 % 60)
    }

    /// The module's summary line: what records now, else what is next.
    pub fn sched_summary(&self) -> String {
        let s = &self.schedule.scheduler;
        if !s.enabled {
            return "Scheduler is off".to_string();
        }
        if !crate::schedule::window::clock_valid(self.now_secs) {
            return "Clock not set: waiting".to_string();
        }
        let cur = s.current_jobs();
        if let Some(j) = cur
            .first()
            .and_then(|id| s.jobs.iter().find(|j| j.id == *id))
        {
            return match cur.len() {
                1 => format!("REC {}", j.name()),
                n => format!("REC {} +{}", j.name(), n - 1),
            };
        }
        match s.next_start(self.now_secs) {
            Some((i, t)) => format!("Next {} {}", self.sched_when(t), s.jobs[i].name()),
            None => "No jobs due".to_string(),
        }
    }

    /// Status of the selected job for its details line.
    pub fn sched_job_status(&self, idx: usize) -> String {
        if !self.schedule.viewing_active() {
            return match self.schedule.jobs().get(idx) {
                Some(j) if !j.enabled => "Off".to_string(),
                _ => format!("List not active (active: {})", self.schedule.active_name()),
            };
        }
        if self.sched_is_tuned(idx)
            && let Some(t) = self.sched_tuned()
        {
            let after = t
                .after
                .as_ref()
                .map_or(String::new(), |a| format!(" (after {a})"));
            return format!("Tuned since {}{after}", self.sched_when(t.since));
        }
        let inp = self.sched_inputs();
        let group_off = self
            .schedule
            .jobs()
            .get(idx)
            .is_some_and(|j| j.enabled && j.can_fire() && !self.schedule.fires(j));
        match self.schedule.scheduler.job_state(idx, &inp) {
            JobState::Off if group_off => "Off: its group is switched off".to_string(),
            JobState::Off => "Off".to_string(),
            JobState::VfoGone => match self.schedule.jobs().get(idx) {
                Some(j) => format!("Never: VFO {} gone", j.vfo),
                None => "Never".to_string(),
            },
            JobState::Unavailable => match self.schedule.jobs().get(idx) {
                Some(j) => format!("Never: {} not in this build", j.tuning.vfo_type),
                None => "Never".to_string(),
            },
            JobState::SchedulerOff => "Scheduler is off".to_string(),
            JobState::ClockNotSet => "Clock not set: waiting".to_string(),
            JobState::Active { until } => format!("REC until {}", self.sched_when(until)),
            JobState::Skipped { until } => format!("Skipped to {}", self.sched_when(until)),
            JobState::Waiting { why, .. } => match why {
                Wait::ManualRecording => "Waits: manual recording".to_string(),
                Wait::SourceStopped => "Waits: source stopped".to_string(),
                Wait::OtherJob => "Waits: another job".to_string(),
                Wait::CenterHeld(by) => format!("Waits: center held by {by}"),
                Wait::NoFreeVfo => {
                    let max = crate::vfo::radio::MAX_VFOS;
                    format!("Waits: no free VFO ({max} of {max})")
                }
                Wait::Retry(t) => {
                    format!("Source failed: retry {}s", t.saturating_sub(self.now_secs))
                }
            },
            JobState::Idle { next: Some(t) } => format!("Next {}", self.sched_when(t)),
            JobState::Idle { next: None } => "Never (no day checked)".to_string(),
        }
    }

    /// "   Then: ▲ Previous Tune (now DSC 1)" for job `idx` of the list
    /// shown, "" without a Then.
    pub fn sched_then_label(&self, idx: usize) -> String {
        let Some(job) = self.schedule.jobs().get(idx) else {
            return String::new();
        };
        if job.group.is_some() {
            // A job in a group: the group's Then (on the group's row).
            return String::new();
        }
        self.sched_then_words(job, job.after(), &job.window)
    }

    /// "   Then: ↴ NAVTEX" for a job (or a group's Record jobs) ending with
    /// Then `after` and window `w`.
    fn sched_then_words(&self, job: &Job, after: After, w: &Window) -> String {
        let jobs = self.schedule.jobs();
        let groups = self.schedule.groups();
        let name = |id: u64| {
            jobs.iter()
                .find(|j| j.id == id)
                .map(|j| j.name().to_string())
                .or_else(|| {
                    groups
                        .iter()
                        .find(|g| g.id == id)
                        .map(|g| format!("group {}", g.name))
                })
        };
        match after {
            After::None => String::new(),
            After::PrevTune => {
                // The one its next (or open) occurrence would go back to.
                let now = self.now_secs;
                let occ = w
                    .occurrence_at(now)
                    .or_else(|| w.next_start_after(now))
                    .unwrap_or(now);
                let mut probe = crate::schedule::planner::Scheduler::new(jobs.to_vec(), false);
                probe.groups = groups.to_vec();
                let targets = probe.then_targets(job, occ);
                match targets.first() {
                    Some(t) => match t.group.and_then(|g| groups.iter().find(|x| x.id == g)) {
                        Some(g) if t.group != job.group => {
                            format!("   Then: ▲ Previous Tune (now group {})", g.name)
                        }
                        _ => format!("   Then: ▲ Previous Tune (now {})", t.name()),
                    },
                    None => "   Then: ▲ Previous Tune (none found)".to_string(),
                }
            }
            After::Job(id) => match name(id) {
                Some(n) if id != job.id => format!("   Then: ↴ {n}"),
                _ => "   Then: ↴ (job gone: stays)".to_string(),
            },
        }
    }

    /// "   Then: ..." for group `id`: its Then, worded for its first
    /// Record job ("" without one).
    pub fn sched_group_then_label(&self, id: u64) -> String {
        let Some(g) = self.schedule.group(id) else {
            return String::new();
        };
        let Some(rec) = self
            .schedule
            .jobs()
            .iter()
            .find(|j| j.group == Some(id) && j.records() && !j.is_own())
        else {
            return String::new();
        };
        self.sched_then_words(rec, g.after, &g.window)
    }

    /// The state of group `id`: Off, recording, next start.
    pub fn sched_group_status(&self, id: u64) -> String {
        let Some(g) = self.schedule.group(id) else {
            return String::new();
        };
        let members = self.schedule.members(id);
        if members.is_empty() {
            return "Empty: it does nothing".to_string();
        }
        if !g.enabled {
            return "Off".to_string();
        }
        if !self.schedule.viewing_active() {
            return format!("List not active (active: {})", self.schedule.active_name());
        }
        let s = &self.schedule.scheduler;
        if !s.enabled {
            return "Scheduler is off".to_string();
        }
        if !crate::schedule::window::clock_valid(self.now_secs) {
            return "Clock not set: waiting".to_string();
        }
        let jobs = self.schedule.jobs();
        let cur = s.current_jobs();
        let rec = members
            .iter()
            .filter(|i| cur.contains(&jobs[**i].id))
            .count();
        let w = g.fire_window();
        if rec > 0 {
            let until = w
                .occurrence_at(self.now_secs)
                .map(|o| w.end_of(o))
                .unwrap_or(self.now_secs);
            return format!(
                "REC {rec} of {} until {}",
                members.len(),
                self.sched_when(until)
            );
        }
        match w.next_start_after(self.now_secs) {
            Some(t) => format!("Next {}", self.sched_when(t)),
            None => "Never (no day checked)".to_string(),
        }
    }

    /// The selected job's schedule and tuning: "0600-0630 MoWe USB 518".
    pub fn sched_job_details(&self, idx: usize) -> String {
        let Some(job) = self.schedule.jobs().get(idx) else {
            return String::new();
        };
        let w = if self.schedule.local_time {
            job.window.shifted(self.utc_offset_min)
        } else {
            job.window
        };
        let t = job.resolve_tuning(&self.bookmarks.store);
        let missing = if job.find_bookmark(&self.bookmarks.store).is_none() {
            " (bookmark gone)"
        } else {
            ""
        };
        format!(
            "{} {} {} {}{missing}",
            job.time_label(&w),
            w.days_label(),
            t.mode_label(),
            crate::ui::bookmark_view::khz_label(t.frequency_hz)
        )
        .replace("  ", " ")
    }
}

/// A center for the channels `ranges` (absolute Hz, all fitting in
/// `usable`): the midpoint of their extremes, moved off any channel so no
/// VFO sits on the center's DC spike when there is room, in whole kHz.
pub fn fit_center(ranges: &[(f64, f64)], usable: f64) -> u64 {
    let lo = ranges.iter().map(|r| r.0).fold(f64::MAX, f64::min);
    let hi = ranges.iter().map(|r| r.1).fold(f64::MIN, f64::max);
    let mid = (lo + hi) / 2.0;
    let fits = |c: f64| lo >= c - usable / 2.0 && hi <= c + usable / 2.0;
    let clear = |c: f64| !ranges.iter().any(|r| c >= r.0 && c <= r.1);
    let khz = |c: f64| (c / 1000.0).round() * 1000.0;
    if clear(khz(mid)) && fits(khz(mid)) {
        return khz(mid) as u64;
    }
    // The edges of the channels, 1 kHz off, nearest to the midpoint first.
    let mut cands: Vec<f64> = ranges
        .iter()
        .flat_map(|r| {
            [
                (r.0 / 1000.0).floor() * 1000.0 - 1000.0,
                (r.1 / 1000.0).ceil() * 1000.0 + 1000.0,
            ]
        })
        .collect();
    cands.sort_by(|a, b| (a - mid).abs().total_cmp(&(b - mid).abs()));
    cands
        .into_iter()
        .find(|c| clear(*c) && fits(*c))
        .unwrap_or(khz(mid))
        .max(0.0) as u64
}

/// The planner's lane of VFO `v`: its name, or `(own) <id>` for a job's
/// own VFO.
fn sched_lane_of(v: &crate::vfo::model::Vfo) -> String {
    match v.job {
        Some(id) => crate::schedule::job::own_lane(id),
        None => v.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::fit_center;
    use crate::app::{AppState, PopupTarget, RunState};
    use crate::bookmarks::model::{Bookmark, BookmarkList, BookmarkStore};
    use crate::record::RecType;
    use crate::schedule::editor::SchedEditorOutcome;
    use crate::schedule::job::{Job, JobAction, OWN};
    use crate::schedule::module::SchedRequest;
    use crate::vfo::model::Mode;

    /// 2026-11-09 (a Monday) 00:00 UTC.
    const MON: u64 = 1_794_182_400;
    const H: u64 = 3_600;

    fn navtex() -> Bookmark {
        Bookmark {
            name: "NAVTEX".into(),
            frequency_hz: 518_000,
            start_utc: 600,
            end_utc: 630,
            settings: crate::bookmarks::model::voice_part(Mode::Usb, Some(2_400.0), None),
            ..Bookmark::default()
        }
    }

    #[test]
    fn the_bookmark_picker_shows_one_list_and_switches_lists() {
        let mut s = state_with_bookmark();
        let mut store = s.bookmarks.store.clone();
        let mut general = BookmarkList::new("General");
        for (n, f) in [("Alpha", 6_000_000), ("Beta", 7_000_000)] {
            general.bookmarks.push(Bookmark {
                name: n.into(),
                frequency_hz: f,
                ..navtex()
            });
        }
        store.lists.push(general);
        store.lists.push(BookmarkList::new("Empty"));
        s.bookmarks.replace_store(store);
        s.schedule_request(SchedRequest::Add);
        let items = |s: &AppState| s.popup.as_ref().unwrap().items.clone();
        assert_eq!(s.popup_target, Some(PopupTarget::ScheduleBookmark));
        let shown = items(&s);
        assert_eq!(shown[0], "◂ List: Ships ▸");
        assert_eq!(shown.len(), 2, "only Ships' bookmark: {shown:?}");
        assert_eq!(s.popup.as_ref().unwrap().cursor, 1, "on the bookmark");
        // Right: the next list
        s.popup_side(1);
        assert_eq!(items(&s)[0], "◂ List: General ▸");
        assert_eq!(items(&s)[2], "Beta (7000 kHz)");
        s.popup_side(1);
        assert_eq!(items(&s)[1], "(no bookmarks in this list)");
        // the empty line keeps the picker
        s.popup.as_mut().unwrap().cursor = 1;
        s.popup_confirm();
        assert_eq!(s.popup_target, Some(PopupTarget::ScheduleBookmark));
        // ENTER on the List row: choose a list, Esc goes back
        s.popup.as_mut().unwrap().cursor = 0;
        s.popup_confirm();
        assert_eq!(s.popup_target, Some(PopupTarget::ScheduleBookmarkList));
        assert_eq!(items(&s), ["Ships (1)", "General (2)", "Empty (0)"]);
        s.popup_cancel();
        assert_eq!(items(&s)[0], "◂ List: Empty ▸");
        s.popup.as_mut().unwrap().cursor = 0;
        s.popup_confirm();
        s.popup.as_mut().unwrap().cursor = 1;
        s.popup_confirm();
        assert_eq!(items(&s)[0], "◂ List: General ▸");
        s.popup.as_mut().unwrap().cursor = 2;
        s.popup_confirm();
        let r = s.sched_editor.as_ref().unwrap().bookmark.clone().unwrap();
        assert_eq!((r.list.as_str(), r.name.as_str()), ("General", "Beta"));
        // reopened: on the editor's bookmark's list and row
        s.open_sched_bookmark_picker();
        assert_eq!(items(&s)[0], "◂ List: General ▸");
        assert_eq!(s.popup.as_ref().unwrap().cursor, 2);
    }

    fn state_with_bookmark() -> AppState {
        let mut s = AppState::default();
        let mut l = BookmarkList::new("Ships");
        l.bookmarks.push(navtex());
        s.bookmarks.replace_store(BookmarkStore {
            lists: vec![l],
            ..BookmarkStore::default()
        });
        s
    }

    /// Add a job for NAVTEX through the UI path: [Add], pick, [Apply].
    fn add_navtex_job(s: &mut AppState, rec: RecType) {
        s.schedule_request(SchedRequest::Add);
        assert_eq!(s.popup_target, Some(PopupTarget::ScheduleBookmark));
        s.popup_confirm();
        let ed = s.sched_editor.as_mut().unwrap();
        ed.record_native = rec == RecType::Audio;
        ed.record_baseband = rec == RecType::Baseband;
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        assert!(s.sched_editor.is_none(), "saved and closed");
    }

    #[test]
    fn add_opens_the_bookmark_picker_and_saves_a_bookmark_job() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        let j = &s.schedule.jobs()[0];
        assert_eq!(j.name(), "NAVTEX");
        assert_eq!((j.window.start, j.window.end), (600, 630));
        assert!(s.schedule.take_dirty(), "to be saved");
    }

    #[test]
    fn add_without_bookmarks_explains_why() {
        let mut s = AppState::default();
        s.bookmarks.replace_store(BookmarkStore::default());
        s.schedule_request(SchedRequest::Add);
        assert!(s.popup.is_none());
        let err = s.sched_editor.as_ref().unwrap().error.clone().unwrap();
        assert!(err.contains("add one in Bookmarks"));
    }

    #[test]
    fn a_job_tunes_master_to_the_bookmark_records_and_cleans_up() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Baseband);
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.run, RunState::Running, "auto start");
        assert_eq!(s.center_hz(), 518_000, "main frequency = bookmark");
        let v = s.radio.active();
        assert_eq!(v.frequency_hz, 518_000);
        assert_eq!(v.mode, Mode::Usb);
        assert_eq!(v.bandwidth_hz, 2_400.0);
        assert!(v.recording);
        assert!(v.rec.baseband && !v.rec.native, "the job's outputs");
        assert_eq!(s.sched_summary(), "REC NAVTEX");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert_eq!(s.run, RunState::Stopped, "auto stop");
        assert!(!s.radio.active().recording);
        let rec = s.radio.active().rec;
        assert!(rec.native && !rec.baseband, "the VFO's choice restored");
    }

    #[test]
    fn a_job_with_its_own_vfo_makes_it_records_and_removes_it() {
        let mut s = state_with_bookmark();
        s.center_freq = crate::freq::FreqEntry::new(520_000);
        s.radio.active_mut_freq(521_000);
        add_navtex_job(&mut s, RecType::Audio);
        let mut j = s.schedule.jobs()[0].clone();
        j.vfo = OWN.into();
        j.center = false;
        s.schedule.save_job(Some(0), j);
        let id = s.schedule.jobs()[0].id;
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.radio.vfos().len(), 2, "its VFO is made");
        let v = &s.radio.vfos()[1];
        assert_eq!((v.name.as_str(), v.job), ("NAVTEX", Some(id)));
        assert_eq!(
            (v.frequency_hz, v.recording, v.collapsed),
            (518_000, true, true)
        );
        assert_eq!(s.radio.active().name, "Master", "not made active");
        assert!(!s.radio.active().recording);
        assert!(
            !s.to_config().vfo.contains_key("NAVTEX"),
            "never saved in the profile"
        );
        assert_eq!(s.sched_job_vfo_label(&s.schedule.jobs()[0]), "2 NAVTEX");
        s.schedule_tick(MON + 6 * H + 60);
        assert!(s.radio.vfos()[1].recording, "it goes on");
        // the window ends: the VFO goes
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert_eq!(s.radio.vfos().len(), 1);
        assert_eq!(s.sched_job_vfo_label(&s.schedule.jobs()[0]), OWN);
        // next week the user removes it: asked, and the run is skipped
        s.schedule_tick(MON + 6 * H + 7 * 24 * H);
        assert_eq!(s.radio.vfos().len(), 2);
        s.radio.focus_vfo(1);
        s.sync_slots();
        assert_eq!(s.radio.manage_kinds(), &[0, 2], "no [Rename]");
        s.ask_remove_vfo();
        assert_eq!(
            s.popup.as_ref().unwrap().title,
            "This VFO belongs to job 0600 NAVTEX: stop the job?"
        );
        s.popup.as_mut().unwrap().cursor = 1;
        s.popup_confirm();
        assert_eq!(s.radio.vfos().len(), 1);
        s.schedule_tick(MON + 6 * H + 7 * 24 * H + 60);
        assert_eq!(s.radio.vfos().len(), 1, "skipped: not made again");
    }

    #[test]
    fn a_job_with_its_own_vfo_waits_for_a_free_vfo() {
        let mut s = state_with_bookmark();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        let max = crate::vfo::radio::MAX_VFOS;
        for n in 1..max {
            s.radio.add_vfo(&format!("V{n}"), c, r).unwrap();
        }
        s.radio.focus_vfo(0);
        s.sync_slots();
        add_navtex_job(&mut s, RecType::Audio);
        let mut j = s.schedule.jobs()[0].clone();
        j.vfo = OWN.into();
        s.schedule.save_job(Some(0), j);
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.radio.vfos().len(), max);
        assert_eq!(s.sched_job_status(0), "Waits: no free VFO (12 of 12)");
        s.radio.remove_vfo(3).unwrap();
        s.schedule_tick(MON + 6 * H + 60);
        assert_eq!(s.radio.vfos()[max - 1].job, Some(s.schedule.jobs()[0].id));
        assert!(s.radio.vfos()[max - 1].recording);
    }

    #[test]
    fn a_turn_off_job_switches_its_vfo_off_unless_it_records() {
        let mut s = state_with_bookmark();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.focus_vfo(0);
        s.sync_slots();
        // a Tune only job switches Ship on at 0600, a Turn off job off at 0800
        add_navtex_job(&mut s, RecType::Audio);
        let mut tune = s.schedule.jobs()[0].clone();
        tune.vfo = "Ship".into();
        tune.action = JobAction::Tune;
        s.schedule.save_job(Some(0), tune);
        let off = Job {
            action: JobAction::Off,
            bookmark: Default::default(),
            tuning: Default::default(),
            window: crate::schedule::window::Window::new(800, 801, [true; 7]),
            vfo: "Ship".into(),
            ..Job::default()
        };
        s.schedule.save_job(None, off);
        s.radio.set_enabled(1, false);
        s.schedule_tick(MON + 6 * H);
        assert!(s.radio.vfos()[1].enabled, "on for the Tune only job");
        let center = s.center_hz();
        s.schedule_tick(MON + 8 * H);
        assert!(!s.radio.vfos()[1].enabled, "off at 0800");
        assert_eq!(s.center_hz(), center, "the center stays");
        assert!(s.radio.vfos()[0].enabled, "Master untouched");
        // the next day the user records on Ship over 0800: it stays on
        s.schedule_tick(MON + 30 * H);
        assert!(s.radio.vfos()[1].enabled);
        s.radio.focus_vfo(1);
        s.toggle_recording();
        assert!(s.radio.vfos()[1].recording);
        s.radio.focus_vfo(0);
        s.schedule_tick(MON + 32 * H);
        assert!(s.radio.vfos()[1].enabled && s.radio.vfos()[1].recording);
    }

    #[test]
    fn a_job_on_another_vfo_records_there_while_the_user_stays_on_master() {
        let mut s = state_with_bookmark();
        // the user listens near 518 kHz on Master; Ship is the job's VFO
        s.center_freq = crate::freq::FreqEntry::new(520_000);
        s.radio.active_mut_freq(521_000);
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.focus_vfo(0);
        s.sync_slots();
        add_navtex_job(&mut s, RecType::Audio);
        assert_eq!(
            s.schedule.jobs()[0].vfo,
            "Master",
            "a new job takes the active VFO"
        );
        let mut j = s.schedule.jobs()[0].clone();
        j.vfo = "Ship".into();
        j.center = false;
        s.schedule.save_job(Some(0), j);
        s.schedule_tick(MON + 6 * H);
        let (m, ship) = (&s.radio.vfos()[0], &s.radio.vfos()[1]);
        assert_eq!(s.radio.active().name, "Master", "the active VFO stays");
        assert_eq!((m.frequency_hz, m.recording), (521_000, false));
        assert_eq!((ship.frequency_hz, ship.recording), (518_000, true));
        assert_eq!(s.center_hz(), 520_000, "518 kHz fits: the center stays");
        // switching VFOs is not the user stopping the job
        s.radio.focus_vfo(1);
        s.schedule_tick(MON + 6 * H + 60);
        s.radio.focus_vfo(0);
        s.schedule_tick(MON + 6 * H + 120);
        assert!(s.radio.vfos()[1].recording);
        assert_eq!(
            s.schedule.scheduler.current_on("Ship"),
            Some(s.schedule.jobs()[0].id)
        );
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(!s.radio.vfos()[1].recording, "Ship's recording ends");
        assert_eq!(s.radio.active().name, "Master");
        // a renamed VFO keeps its jobs
        s.radio.focus_vfo(1);
        s.radio.rename_vfo(1, "Coast").unwrap();
        s.schedule.rename_vfo("Ship", "Coast");
        assert_eq!(s.schedule.jobs()[0].vfo, "Coast");
        // a disabled VFO is enabled for the run and disabled after it
        s.radio.set_enabled(1, false);
        s.schedule_tick(MON + 6 * H + 7 * 24 * H);
        assert!(s.radio.vfos()[1].enabled && s.radio.vfos()[1].recording);
        s.schedule_tick(MON + 6 * H + 7 * 24 * H + 30 * 60);
        assert!(!s.radio.vfos()[1].enabled, "back off");
        // removed: the job never fires
        s.radio.focus_vfo(0);
        s.radio.remove_vfo(1).unwrap();
        assert_eq!(s.sched_job_status(0), "Never: VFO Coast gone");
    }

    #[test]
    fn fit_center_takes_the_midpoint_off_the_channels() {
        // two channels 100 kHz apart: the midpoint is clear
        assert_eq!(
            fit_center(
                &[(8_414_000.0, 8_415_000.0), (8_514_000.0, 8_515_000.0)],
                1e6
            ),
            8_465_000
        );
        // one channel: moved just off it
        assert_eq!(fit_center(&[(518_000.0, 520_400.0)], 1e6), 517_000);
        // no room to move: the midpoint stays
        assert_eq!(
            fit_center(&[(0.0, 1_000.0), (1_000.0, 2_000.0)], 2_100.0),
            1_000
        );
    }

    #[test]
    fn a_tune_watch_on_another_vfo_is_named_when_a_job_moves_it_out() {
        let mut s = state_with_bookmark();
        s.now_secs = MON;
        let mut far = navtex();
        far.name = "Far".into();
        far.frequency_hz = 14_200_000;
        let mut store = s.bookmarks.store.clone();
        store.lists[0].bookmarks.push(far);
        s.bookmarks.replace_store(store);
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.focus_vfo(0);
        s.sync_slots();
        // a Tune only watch on Master at 0600
        add_navtex_job(&mut s, RecType::Audio);
        let mut j = s.schedule.jobs()[0].clone();
        j.action = JobAction::Tune;
        s.schedule.save_job(Some(0), j);
        // Far on Ship at 0700 sets the center to its bookmark
        s.schedule_request(SchedRequest::Add);
        let far_i = s
            .sched_pick
            .iter()
            .position(|p| p.is_some_and(|(_, i)| i == 1))
            .unwrap();
        s.popup = None;
        s.sched_pick_confirm(far_i);
        let ed = s.sched_editor.as_mut().unwrap();
        ed.set_vfo_index(1);
        for (t, v) in [(&mut ed.start, "0700"), (&mut ed.end, "0730")] {
            t.set(v);
        }
        assert_eq!(s.sched_editor_span(), "moves 1 Master out of span");
        s.sched_editor_outcome(SchedEditorOutcome::Fit);
        assert_eq!(
            s.sched_editor.as_ref().unwrap().error.as_deref(),
            Some("Fit this job alone: NAVTEX on 1 Master left out")
        );
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        assert!(s.sched_editor.is_none(), "a watch holds nothing: saved");
        let i = s
            .schedule
            .jobs()
            .iter()
            .position(|j| j.name() == "Far")
            .unwrap();
        let far = s.schedule.jobs()[i].clone();
        assert_eq!(
            s.sched_moves_words(&far, Some(i)),
            "moves 1 Master out of span"
        );
        assert!(!s.sched_clash(i), "not a conflict");
    }

    #[test]
    fn the_editor_fits_checks_and_names_the_other_vfos() {
        let mut s = state_with_bookmark();
        let mut far = navtex();
        far.name = "Far".into();
        far.frequency_hz = 14_200_000;
        let mut store = s.bookmarks.store.clone();
        store.lists[0].bookmarks.push(far);
        s.bookmarks.replace_store(store);
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.focus_vfo(0);
        s.sync_slots();
        // job 1: NAVTEX on Master, baseband
        add_navtex_job(&mut s, RecType::Baseband);
        // job 2: Far on Ship at the same time
        s.schedule_request(SchedRequest::Add);
        let far_i = s
            .sched_pick
            .iter()
            .position(|p| p.is_some_and(|(_, i)| i == 1))
            .unwrap();
        s.popup = None;
        s.sched_pick_confirm(far_i);
        let ed = s.sched_editor.as_mut().unwrap();
        ed.set_vfo_index(1);
        for (t, v) in [(&mut ed.start, "0600"), (&mut ed.end, "0630")] {
            t.set(v);
        }
        assert_eq!(s.sched_editor_span(), "1 Master 518 out of span");
        // Fit: they cannot share the span, so this job alone
        s.sched_editor_outcome(SchedEditorOutcome::Fit);
        let ed = s.sched_editor.as_ref().unwrap();
        assert!(
            ed.center_hz()
                .is_some_and(|h| h.abs_diff(14_200_000) < 5_000)
        );
        assert_eq!(
            ed.error.as_deref(),
            Some("Fit this job alone: NAVTEX on 1 Master left out")
        );
        // a fixed center away from its own channel is refused
        let ed = s.sched_editor.as_mut().unwrap();
        ed.set_center_hz(Some(9_000_000));
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        let ed = s.sched_editor.as_mut().unwrap();
        assert_eq!(
            ed.error.as_deref(),
            Some("Far does not fit the span at 9 000 000 Hz")
        );
        // the baseband is the whole span's: one job records it
        ed.set_center_hz(None);
        ed.record_baseband = true;
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        let ed = s.sched_editor.as_mut().unwrap();
        assert_eq!(
            ed.error.as_deref(),
            Some("Baseband already recorded by NAVTEX on 1 Master")
        );
        // saved with a warning
        ed.record_baseband = false;
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        assert!(s.sched_editor.is_none());
        assert_eq!(s.popup_target, Some(PopupTarget::Notice));
        assert_eq!(
            s.popup.as_ref().unwrap().title,
            "! Saved, but out of span while it runs: NAVTEX on 1 Master"
        );
        let j = s
            .schedule
            .jobs()
            .iter()
            .find(|j| j.name() == "Far")
            .unwrap();
        assert_eq!(j.vfo, "Ship");
        // both are marked `!`: neither fits the other's center
        assert!(s.sched_clash(0) && s.sched_clash(1));
        let far = s
            .schedule
            .jobs()
            .iter()
            .position(|j| j.name() == "Far")
            .unwrap();
        assert_eq!(s.sched_clash_words(far), "! NAVTEX on 1 Master out of span");
        assert!(
            !s.schedule.scheduler.conflicts(0),
            "not an overlap on one VFO"
        );
    }

    #[test]
    fn switching_the_scheduler_on_tunes_back_to_the_current_tune_job() {
        use crate::schedule::module::SchedSetting;
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].action = JobAction::Tune;
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.radio.active().frequency_hz, 518_000);
        // Off for casual listening, tuned elsewhere and stopped.
        s.schedule.flip(SchedSetting::Enabled);
        s.schedule_tick(MON + 7 * H);
        s.radio.active_mut_freq(7_040_000);
        s.run = RunState::Stopped;
        // On again: back on NAVTEX, the source started (Auto).
        s.schedule.flip(SchedSetting::Enabled);
        s.schedule_tick(MON + 8 * H);
        assert_eq!(s.radio.active().frequency_hz, 518_000);
        assert_eq!(s.run, RunState::Running);
        // Only once: retuning by hand afterwards is left alone.
        s.radio.active_mut_freq(7_040_000);
        s.schedule_tick(MON + 8 * H + 60);
        assert_eq!(s.radio.active().frequency_hz, 7_040_000);
    }

    #[test]
    fn activating_a_list_resumes_its_open_recording() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.create_list("Other").unwrap(); // shown, not active
        s.schedule.select_list(1);
        s.schedule.activate_view(); // Other runs: nothing in it
        s.schedule_tick(MON + 6 * H + 60);
        assert!(!s.radio.active().recording);
        s.schedule.select_list(0);
        s.schedule.activate_view();
        s.schedule_tick(MON + 6 * H + 120);
        assert!(s.radio.active().recording, "NAVTEX 0600-0630 records");
    }

    #[test]
    fn a_tune_only_job_tunes_once_and_leaves_the_source_running() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].action = JobAction::Tune;
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.run, RunState::Running, "auto start");
        assert_eq!(s.radio.active().frequency_hz, 518_000);
        assert_eq!(s.radio.active().mode, Mode::Usb);
        assert!(!s.radio.active().recording, "tune only");
        assert_eq!(s.sched_summary(), "Next Tu 06:00 UTC NAVTEX");
        assert_eq!(
            s.sched_job_status(0),
            "Tuned since Mo 06:00 UTC",
            "the tuning in effect (0.4.11)"
        );
        assert!(s.sched_is_tuned(0));
        assert!(s.sched_job_details(0).starts_with("0600 "), "no end");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert_eq!(s.run, RunState::Running, "left on for listening");
        // A retune ends it.
        s.radio.active_mut_freq(7_040_000);
        assert!(!s.sched_is_tuned(0));
        assert_eq!(s.sched_job_status(0), "Next Tu 06:00 UTC");
    }

    #[test]
    fn a_record_job_then_tunes_back_to_the_previous_tune_job() {
        use crate::schedule::job::{After, Job};
        use crate::schedule::window::Window;
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        // DSC at 05:00 (tune only), then NAVTEX 06:00-06:30 records.
        let dsc = Job {
            id: 9,
            action: JobAction::Tune,
            bookmark: crate::schedule::job::BookmarkRef {
                list: "Ships".into(),
                name: "DSC".into(),
            },
            tuning: crate::schedule::job::Tuning {
                frequency_hz: 2_187_500,
                ..s.schedule.scheduler.jobs[0].tuning.clone()
            },
            window: Window::new(500, 501, [true; 7]),
            ..Job::default()
        };
        s.schedule.scheduler.jobs.insert(0, dsc);
        s.schedule.scheduler.jobs[1].after = After::PrevTune;
        assert_eq!(s.sched_then_label(1), "   Then: ▲ Previous Tune (now DSC)");
        s.schedule_tick(MON + 5 * H);
        assert!(s.sched_is_tuned(0));
        s.schedule_tick(MON + 6 * H);
        assert!(s.radio.active().recording);
        assert!(!s.sched_is_tuned(0), "the recording is in effect");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(!s.radio.active().recording);
        assert_eq!(s.radio.active().frequency_hz, 2_187_500, "back on DSC");
        assert_eq!(s.run, RunState::Running, "left on for it");
        assert!(s.sched_is_tuned(0));
        assert_eq!(
            s.sched_job_status(0),
            "Tuned since Mo 06:30 UTC (after NAVTEX)"
        );
    }

    #[test]
    fn f9_runs_the_selected_job_now_for_its_length() {
        use crate::ui::run::{Action, apply_action};
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio); // 06:00-06:30
        s.nav.focus = crate::ui::nav::Focus::Schedule;
        s.schedule.select_job(0);
        let noon = MON + 12 * H;
        s.now_secs = noon;
        s.schedule.scheduler.enabled = false;
        apply_action(&mut s, Action::FKey(9));
        assert!(!s.radio.active().recording, "the scheduler is Off");
        assert_eq!(s.popup_target, Some(PopupTarget::Notice), "says so");
        s.popup_cancel();
        s.schedule.scheduler.enabled = true;
        apply_action(&mut s, Action::FKey(9));
        assert!(s.radio.active().recording, "at once");
        assert_eq!(s.radio.active().frequency_hz, 518_000);
        assert_eq!(s.run, RunState::Running);
        s.schedule_tick(noon + 29 * 60);
        assert!(s.radio.active().recording);
        s.schedule_tick(noon + 30 * 60);
        assert!(!s.radio.active().recording, "its length is over");
    }

    #[test]
    fn a_record_job_records_into_its_own_folder() {
        use crate::schedule::editor::SchedEditorField;
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        let type_dir = s
            .rec_dir_of(&s.schedule.jobs()[0].tuning.vfo_type)
            .to_string();
        // the editor: the VFO's folder shown, a prompt with [Browse…]
        s.schedule_request(SchedRequest::Edit(0));
        let ed = s.sched_editor.as_mut().unwrap();
        assert_eq!(ed.default_rec_dir, type_dir);
        assert!(
            ed.choice_label(SchedEditorField::RecDir)
                .starts_with("the VFO's: ")
        );
        ed.select_field(SchedEditorField::RecDir);
        let out = ed.enter();
        assert_eq!(out, SchedEditorOutcome::PickFolder);
        s.sched_editor_outcome(out);
        assert_eq!(s.prompt_target, Some(crate::app::PromptTarget::SchedRecDir));
        assert!(
            crate::app::PromptTarget::SchedRecDir.is_folder(),
            "[Browse…]"
        );
        // F3 from the empty field: the folder dialog; Cancel: back to it
        s.prompt_browse();
        assert!(s.file_browser.is_some() && s.prompt.is_none());
        s.file_browser_outcome(crate::ui::file_browser::Outcome::Cancel);
        assert!(s.file_browser.is_none());
        assert_eq!(s.prompt_target, Some(crate::app::PromptTarget::SchedRecDir));
        s.prompt.as_mut().unwrap().input.set(" /data/navtex-jobs ");
        s.prompt_confirm();
        assert!(s.prompt.is_none());
        assert_eq!(
            s.sched_editor.as_ref().unwrap().rec_dir,
            "/data/navtex-jobs"
        );
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        assert_eq!(s.schedule.jobs()[0].rec_dir, "/data/navtex-jobs");
        // the run: its folder while it records, the VFO's again after
        assert_eq!(s.recording_dir(), s.active_rec_dir());
        s.schedule_tick(MON + 6 * H);
        assert!(s.radio.active().recording);
        assert_eq!(s.recording_dir(), "/data/navtex-jobs");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(!s.radio.active().recording);
        assert_eq!(s.recording_dir(), s.active_rec_dir());
        // empty: the VFO's folder
        s.schedule.scheduler.jobs[0].rec_dir.clear();
        s.schedule_tick(MON + 7 * 24 * H + 6 * H);
        assert!(s.radio.active().recording);
        assert_eq!(s.recording_dir(), s.active_rec_dir());
        // a Stop by hand ends the job's folder too
        s.radio.set_job_rec_dir("/elsewhere");
        s.radio.toggle_recording();
        assert_eq!(s.radio.active().rec_dir, None);
    }

    #[test]
    fn the_editor_offers_then_choices_and_saves_one() {
        use crate::schedule::editor::SchedEditorField;
        use crate::schedule::job::After;
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        add_navtex_job(&mut s, RecType::Audio);
        let other = s.schedule.jobs()[1].id;
        s.schedule_request(SchedRequest::Edit(0));
        let ed = s.sched_editor.as_mut().unwrap();
        assert_eq!(ed.after_jobs, [(other, "0600-0630 NAVTEX".to_string())]);
        ed.select_field(SchedEditorField::Then);
        assert_eq!(ed.choice_label(SchedEditorField::Then), "◂ None: stay ▸");
        ed.horizontal(1);
        assert_eq!(ed.after, After::PrevTune);
        let out = ed.enter();
        s.sched_editor_outcome(out);
        assert_eq!(s.popup_target, Some(PopupTarget::ScheduleThen));
        s.popup.as_mut().unwrap().down();
        s.popup_confirm();
        assert_eq!(s.sched_editor.as_ref().unwrap().after, After::Job(other));
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        assert_eq!(s.schedule.jobs()[0].after, After::Job(other));
        // Tune only: Then is disabled and not saved.
        s.schedule_request(SchedRequest::Edit(0));
        let ed = s.sched_editor.as_mut().unwrap();
        ed.activate(SchedEditorField::TuneOnly);
        assert!(!ed.is_enabled(SchedEditorField::Then));
        assert_eq!(ed.build().unwrap().after, After::None);
    }

    #[test]
    fn a_manual_recording_during_a_tune_job_is_kept_with_its_source() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].action = JobAction::Tune;
        s.schedule_tick(MON + 6 * H);
        s.toggle_recording(); // the user records what they hear
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(s.radio.active().recording, "the user's recording goes on");
        assert_eq!(s.run, RunState::Running, "and keeps the source");
    }

    #[test]
    fn a_source_stopped_after_a_tune_job_is_not_restarted() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].action = JobAction::Tune;
        s.schedule_tick(MON + 6 * H);
        s.toggle_run(); // Stop
        s.schedule_tick(MON + 6 * H + 30);
        assert_eq!(s.run, RunState::Stopped, "fired once");
    }

    #[test]
    fn a_muting_job_mutes_the_vfo_and_restores_it() {
        let mut s = state_with_bookmark();
        s.volume = 0.5;
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].mute = true;
        s.schedule_tick(MON + 6 * H);
        assert!(s.radio.active().muted);
        assert!(s.radio.active().recording, "it still records");
        assert_eq!(s.effective_volume(), 0.0);
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(!s.radio.active().muted, "unmuted again");
        assert!((s.effective_volume() - 0.5).abs() < 1e-6);
    }

    #[test]
    fn a_muting_job_keeps_a_vfo_the_user_had_muted_muted() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].mute = true;
        s.radio.set_muted(true);
        s.schedule_tick(MON + 6 * H);
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(s.radio.active().muted, "the user's own mute is restored");
    }

    #[test]
    fn a_job_without_mute_leaves_the_vfo_mute_alone() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.radio.set_muted(true);
        s.schedule_tick(MON + 6 * H);
        assert!(s.radio.active().muted);
        s.radio.set_muted(false); // the user unmutes during the job
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(!s.radio.active().muted, "not touched at the end either");
    }

    #[test]
    fn user_stop_skips_the_job_and_the_master_switch_blocks_it() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule_tick(MON + 6 * H);
        s.toggle_run(); // the user presses Stop
        s.schedule_tick(MON + 6 * H + 60);
        assert_eq!(s.run, RunState::Stopped);
        assert!(s.sched_job_status(0).starts_with("Skipped to Mo 06:30"));
        // Next day, with the scheduler switched off: nothing fires.
        s.schedule.scheduler.enabled = false;
        s.schedule_tick(MON + 30 * H);
        assert_eq!(s.run, RunState::Stopped);
        assert_eq!(s.sched_summary(), "Scheduler is off");
    }

    #[test]
    fn local_time_display_uses_the_offset() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.now_secs = MON;
        assert_eq!(s.sched_summary(), "Next Mo 06:00 UTC NAVTEX");
        s.schedule.local_time = true;
        s.utc_offset_min = 120;
        assert_eq!(s.sched_summary(), "Next Mo 08:00 local NAVTEX");
        assert!(s.sched_job_details(0).starts_with("0800-0830 USB 518"));
    }

    #[test]
    fn remove_asks_first() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule_request(SchedRequest::Remove(0));
        assert_eq!(s.popup_target, Some(PopupTarget::ConfirmRemoveJob(0)));
        s.popup_confirm(); // Cancel is the default
        assert_eq!(s.schedule.jobs().len(), 1);
        s.schedule_request(SchedRequest::Remove(0));
        s.popup_down();
        s.popup_confirm();
        assert!(s.schedule.jobs().is_empty());
    }

    /// A state whose NAVTEX bookmark has VFO type `vfo_type`.
    fn state_with_typed_bookmark(vfo_type: &str) -> AppState {
        let mut s = state_with_bookmark();
        let b = &mut s.bookmarks.store.lists[0].bookmarks[0];
        b.vfo_type = vfo_type.to_string();
        b.settings = serde_json::json!({"speed": "Fast"})
            .as_object()
            .unwrap()
            .clone();
        s
    }

    #[test]
    fn a_job_switches_the_vfo_type_for_its_run_and_restores_it() {
        let mut s = state_with_typed_bookmark(crate::vfo::types::test_type::ID);
        s.radio.set_mode(Mode::Am);
        add_navtex_job(&mut s, RecType::Audio);
        // Make it a Tune-free Record job the test type can run: no native
        // recording for a data type, so record the baseband.
        s.schedule.scheduler.jobs[0].record_native = false;
        s.schedule.scheduler.jobs[0].record_baseband = true;
        s.schedule_tick(MON + 6 * H);
        let v = s.radio.active();
        assert_eq!(v.vfo_type, "Test", "switched for the run");
        assert_eq!(v.mode_label(), "Fast");
        assert!(v.recording);
        s.schedule_tick(MON + 6 * H + 30 * 60);
        let v = s.radio.active();
        assert_eq!(v.vfo_type, "Voice", "restored");
        assert_eq!(v.mode, Mode::Am, "with its settings");
    }

    #[test]
    fn a_job_of_an_unknown_type_never_fires_and_says_why() {
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].tuning.vfo_type = "STANAG".into();
        s.bookmarks.store.lists[0].bookmarks[0].vfo_type = "STANAG".into();
        s.schedule_tick(MON + 6 * H);
        assert!(!s.radio.active().recording);
        assert_eq!(s.run, RunState::Stopped, "no auto start either");
        assert_eq!(s.sched_job_status(0), "Never: STANAG not in this build");
    }

    #[test]
    fn an_unknown_type_bookmark_cannot_be_picked_for_a_job() {
        let mut s = state_with_typed_bookmark("STANAG");
        s.schedule_request(SchedRequest::Add);
        s.popup_confirm();
        let ed = s.sched_editor.as_ref().unwrap();
        assert!(ed.bookmark.is_none());
        assert!(ed.error.as_ref().unwrap().contains("not in this build"));
    }

    fn state_with_dsc_bookmark() -> AppState {
        let mut s = state_with_bookmark();
        let b = &mut s.bookmarks.store.lists[0].bookmarks[0];
        b.vfo_type = crate::vfo::types::DSC.to_string();
        b.settings = Default::default();
        s
    }

    #[test]
    fn a_tune_only_job_switches_the_type_for_good() {
        let mut s = state_with_dsc_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        s.schedule.scheduler.jobs[0].action = JobAction::Tune;
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.radio.active().vfo_type, "DSC");
        // Spec 14.7: it stays until another job or the user changes it.
        s.schedule_tick(MON + 6 * H + 60);
        s.schedule_tick(MON + 8 * H);
        assert_eq!(s.radio.active().vfo_type, "DSC");
        assert!(!s.radio.active().recording);
    }

    #[test]
    fn a_dsc_record_job_without_baseband_decodes_for_its_window_only() {
        let mut s = state_with_dsc_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        let j = &s.schedule.jobs()[0];
        assert!(j.record_native && !j.record_baseband);
        s.schedule_tick(MON + 6 * H);
        let v = s.radio.active();
        assert_eq!(v.vfo_type, "DSC", "switched for the window");
        assert!(
            !v.recording,
            "the messages are always recorded: no file to write"
        );
        // it holds the tuning for the whole window, not one minute
        s.schedule_tick(MON + 6 * H + 60);
        s.schedule_tick(MON + 6 * H + 15 * 60);
        assert_eq!(s.radio.active().vfo_type, "DSC", "still the job's");
        assert_eq!(s.sched_job_status(0), "REC until Mo 06:30 UTC");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert_eq!(s.radio.active().vfo_type, "Voice", "restored at the end");
    }

    #[test]
    fn a_wsjt_record_job_decodes_its_bands_for_the_window() {
        // the WSJT 20m bookmark of the set: In span, every mode
        let mut s = state_with_bookmark();
        let b = &mut s.bookmarks.store.lists[0].bookmarks[0];
        b.vfo_type = crate::vfo::types::WSJT.to_string();
        b.frequency_hz = 14_086_000;
        b.settings = [
            ("channels".to_string(), serde_json::json!("span")),
            ("span_khz".to_string(), serde_json::json!(30.0)),
        ]
        .into_iter()
        .collect();
        add_navtex_job(&mut s, RecType::Audio);
        let j = &s.schedule.jobs()[0];
        assert!(j.record_native && !j.record_baseband, "native locked on");
        s.schedule_tick(MON + 6 * H);
        let v = s.radio.active();
        assert_eq!((v.vfo_type.as_str(), v.frequency_hz), ("WSJT", 14_086_000));
        assert_eq!(v.type_settings()["span_khz"], serde_json::json!(30.0));
        assert!(
            !v.recording,
            "decodes go to the day files: no file to write"
        );
        s.schedule_tick(MON + 6 * H + 15 * 60);
        assert_eq!(s.radio.active().vfo_type, "WSJT", "held for the window");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert_eq!(s.radio.active().vfo_type, "Voice", "restored at the end");
    }

    #[test]
    fn a_message_job_on_its_own_vfo_keeps_it_for_the_window() {
        // SVO Olympia (NAVTEX) on (own) next to DSC 4 on Master, the
        // user's 2026-11-30 schedule: its VFO went a minute after it came.
        let mut s = state_with_dsc_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        let mut j = s.schedule.jobs()[0].clone();
        j.vfo = OWN.into();
        j.center = false;
        s.schedule.save_job(Some(0), j);
        s.schedule_tick(MON + 6 * H);
        assert_eq!(s.radio.vfos().len(), 2, "its VFO is made");
        assert!(!s.radio.vfos()[1].recording, "the messages need no file");
        for m in [1, 2, 15, 29] {
            s.schedule_tick(MON + 6 * H + m * 60);
            assert_eq!(s.radio.vfos().len(), 2, "still there at +{m} min");
        }
        assert!(s.sched_job_status(0).starts_with("REC until"));
        // the user changes its type: the job is over, its VFO goes
        s.with_vfo(1, |s| s.radio.set_type("Voice"));
        s.schedule_tick(MON + 6 * H + 29 * 60 + 30);
        assert_eq!(s.radio.vfos().len(), 1);
        assert!(s.sched_job_status(0).starts_with("Skipped"));
    }

    #[test]
    fn tune_only_watches_on_other_vfos_give_way_and_come_back() {
        use crate::schedule::job::{After, BookmarkRef, Job, Tuning};
        use crate::schedule::window::Window;
        let mut s = AppState {
            run: RunState::Running,
            ..Default::default()
        };
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("A", c, r).unwrap();
        s.radio.add_vfo("B", c, r).unwrap();
        s.radio.focus_vfo(0);
        s.sync_slots();
        let job = |name: &str, hz: u64, ty: &str, vfo: &str, start: u16, end: u16| Job {
            bookmark: BookmarkRef {
                list: "Ships".into(),
                name: name.into(),
            },
            tuning: Tuning {
                frequency_hz: hz,
                vfo_type: ty.into(),
                ..Tuning::default()
            },
            window: Window::new(start, end, [true; 7]),
            action: JobAction::Tune,
            vfo: vfo.into(),
            ..Job::default()
        };
        let navtex = crate::vfo::types::NAVTEX;
        // Master listens at 500 kHz; A watches 518 kHz and sets the
        // center; B watches 490 kHz and keeps it.
        s.schedule
            .save_job(None, job("Home", 500_000, "Voice", "Master", 540, 540));
        s.schedule
            .save_job(None, job("NAVTEX 518", 518_000, navtex, "A", 545, 545));
        let mut b = job("NAVTEX 490", 490_000, navtex, "B", 546, 546);
        b.center = false;
        s.schedule.save_job(None, b);
        // a Record job on Master far away, then back to the previous Tune
        let mut kbc = job("KBC", 15_770_000, "Voice", "Master", 700, 800);
        kbc.action = JobAction::Record;
        kbc.after = After::PrevTune;
        s.schedule.save_job(None, kbc);
        for m in [5 * 60 + 40, 5 * 60 + 45, 5 * 60 + 46] {
            s.schedule_tick(MON + m * 60);
        }
        let in_span = |s: &AppState, i: usize| {
            s.radio.vfos()[i].audible_in(s.center_hz(), s.display_span_hz())
        };
        assert_eq!(s.center_hz(), 518_000, "A set the center, B kept it");
        assert_eq!(s.radio.vfos()[1].vfo_type, navtex);
        assert_eq!(s.radio.vfos()[2].frequency_hz, 490_000);
        assert!(in_span(&s, 1) && in_span(&s, 2));
        // [Fit] for B's Tune only job takes in the watches then in effect
        let bi = s
            .schedule
            .jobs()
            .iter()
            .position(|j| j.name() == "NAVTEX 490")
            .unwrap();
        s.schedule_request(SchedRequest::Edit(bi));
        s.sched_editor.as_mut().unwrap().center = true;
        s.sched_editor_outcome(SchedEditorOutcome::Fit);
        let ed = s.sched_editor.as_ref().unwrap();
        assert_eq!(ed.error, None, "all fit");
        let fit = ed.center_hz().unwrap();
        assert!((490_000..=518_000).contains(&fit), "{fit}");
        assert_eq!(s.sched_editor_span(), "1 Master ok; 2 A ok");
        s.sched_editor = None;
        // the Record job takes the center away: the watches are out of
        // span, nobody skipped
        s.schedule_tick(MON + 7 * H);
        assert_eq!(s.center_hz(), 15_770_000);
        assert!(!in_span(&s, 1) && !in_span(&s, 2));
        // it ends: Previous Tune on Master brings the center back
        s.schedule_tick(MON + 8 * H);
        assert_eq!(s.center_hz(), 500_000);
        assert!(in_span(&s, 1) && in_span(&s, 2), "the watches are back");
        assert_eq!(s.radio.vfos()[1].vfo_type, navtex);
        assert_eq!(s.radio.vfos()[2].vfo_type, navtex);
    }

    #[test]
    fn a_dsc_record_job_with_baseband_records_it() {
        let mut s = state_with_dsc_bookmark();
        add_navtex_job(&mut s, RecType::Baseband);
        s.schedule_tick(MON + 6 * H);
        let v = s.radio.active();
        assert_eq!(v.vfo_type, "DSC");
        assert!(v.recording && v.rec.baseband && v.rec.native);
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert_eq!(s.radio.active().vfo_type, "Voice");
    }

    #[test]
    fn a_group_is_made_filled_from_its_editor_and_removed_by_choice() {
        use crate::schedule::group_editor::{GroupField, GroupOutcome};
        use crate::schedule::module::SchedRow;
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio);
        let navtex = s.schedule.jobs()[0].id;
        // F7: a new group; a name is required and unique.
        s.schedule_request(SchedRequest::AddGroup);
        let type_in = |s: &mut AppState, f: GroupField, text: &str| {
            let ed = s.sched_group_editor.as_mut().unwrap();
            ed.begin_text_edit(f);
            for c in text.chars() {
                ed.type_char(c);
            }
            ed.enter();
        };
        s.sched_group_outcome(GroupOutcome::Apply);
        assert_eq!(
            s.sched_group_editor.as_ref().unwrap().error.as_deref(),
            Some("A group needs a name")
        );
        type_in(&mut s, GroupField::Name, "Watch");
        type_in(&mut s, GroupField::Start, "0800");
        // [Add job…] offers the ungrouped NAVTEX job; it is a Record job,
        // so the group needs an end.
        s.sched_group_outcome(GroupOutcome::AddJob);
        assert_eq!(s.popup_target, Some(PopupTarget::GroupAddJob));
        s.popup_confirm();
        s.sched_group_outcome(GroupOutcome::Apply);
        assert_eq!(
            s.sched_group_editor.as_ref().unwrap().error.as_deref(),
            Some("A Record job needs the group's End")
        );
        type_in(&mut s, GroupField::End, "0900");
        // [Create job…] saves the group and opens the job editor in it.
        s.sched_group_outcome(GroupOutcome::CreateJob);
        assert!(s.sched_group_editor.is_none());
        let g = s.schedule.groups()[0].id;
        let ed = s.sched_editor.as_ref().expect("the job editor");
        assert_eq!(ed.group, Some(g));
        assert_eq!(s.popup_target, Some(PopupTarget::ScheduleBookmark));
        s.popup_confirm();
        s.sched_editor.as_mut().unwrap().action = JobAction::Tune;
        s.sched_editor_outcome(SchedEditorOutcome::Apply);
        // Back in the group editor, with both jobs in order.
        let ged = s
            .sched_group_editor
            .as_ref()
            .expect("the group editor again");
        assert_eq!(ged.original, Some(g));
        assert_eq!(ged.members.len(), 2);
        assert_eq!(ged.members[0].id, navtex);
        s.sched_group_outcome(GroupOutcome::Cancel);
        let jobs = s.schedule.jobs();
        assert!(
            jobs.iter()
                .all(|j| j.group == Some(g) && j.window.start == 800)
        );
        assert_eq!(s.schedule.rows()[0], SchedRow::Group(g));
        // A second group may not take the name.
        s.schedule_request(SchedRequest::AddGroup);
        type_in(&mut s, GroupField::Name, "Watch");
        s.sched_group_outcome(GroupOutcome::Apply);
        assert_eq!(
            s.sched_group_editor.as_ref().unwrap().error.as_deref(),
            Some("\"Watch\" is already a group of this list")
        );
        s.sched_group_outcome(GroupOutcome::Cancel);
        // F8 on the group: Ungroup is the default.
        s.schedule_request(SchedRequest::RemoveGroup(g));
        assert_eq!(s.popup_target, Some(PopupTarget::ConfirmRemoveGroup(g)));
        assert_eq!(s.popup.as_ref().unwrap().cursor, 0);
        s.popup_confirm();
        assert!(s.schedule.groups().is_empty());
        assert_eq!(s.schedule.jobs().len(), 2, "the jobs stay");
        assert!(s.schedule.jobs().iter().all(|j| j.window.start == 800));
    }

    #[test]
    fn a_groups_record_job_tunes_back_to_a_watch_group_when_the_group_ends() {
        use crate::schedule::group::Group;
        use crate::schedule::window::Window;
        let mut s = state_with_bookmark();
        add_navtex_job(&mut s, RecType::Audio); // 0600-0630 Record
        add_navtex_job(&mut s, RecType::Audio);
        let ids: Vec<u64> = s.schedule.jobs().iter().map(|j| j.id).collect();
        // A watch group at 05:00 tuning 2 187.5 kHz; the recordings group
        // 06:00-06:30 goes back to it.
        let mut watch_job = s.schedule.jobs()[1].clone();
        watch_job.action = JobAction::Tune;
        watch_job.tuning.frequency_hz = 2_187_500;
        watch_job.bookmark.name = "DSC".into();
        s.schedule.save_job(Some(1), watch_job);
        let watch = s.schedule.save_group(
            None,
            Group {
                name: "Watch".into(),
                window: Window::new(500, 501, [true; 7]),
                ..Group::default()
            },
            &[ids[1]],
        );
        s.schedule.save_group(
            None,
            Group {
                name: "Fax".into(),
                window: Window::new(600, 630, [true; 7]),
                has_end: true,
                after: crate::schedule::job::After::Job(watch),
                ..Group::default()
            },
            &[ids[0]],
        );
        let rec = s
            .schedule
            .jobs()
            .iter()
            .position(|j| j.id == ids[0])
            .unwrap();
        assert_eq!(s.sched_then_label(rec), "", "a job in a group: the group's");
        let fax = s.schedule.groups()[1].id;
        assert_eq!(s.sched_group_then_label(fax), "   Then: ↴ group Watch");
        s.schedule_tick(MON + 5 * H);
        assert_eq!(s.radio.active().frequency_hz, 2_187_500);
        s.schedule_tick(MON + 6 * H);
        assert!(s.radio.active().recording);
        assert_eq!(s.sched_group_status(fax), "REC 1 of 1 until Mo 06:30 UTC");
        s.schedule_tick(MON + 6 * H + 30 * 60);
        assert!(!s.radio.active().recording);
        assert_eq!(
            s.radio.active().frequency_hz,
            2_187_500,
            "back on the watch"
        );
        // Switched off, the group fires nothing.
        s.schedule.select_group(fax);
        s.schedule.toggle_job();
        let i = s
            .schedule
            .jobs()
            .iter()
            .position(|j| j.id == ids[0])
            .unwrap();
        assert_eq!(s.sched_job_status(i), "Off: its group is switched off");
        assert_eq!(s.sched_group_status(fax), "Off");
        s.schedule_tick(MON + 30 * H);
        assert!(!s.radio.active().recording);
    }

    #[test]
    fn convert_to_group_makes_a_group_of_the_job_with_its_times() {
        use crate::schedule::editor::SchedEditorField;
        use crate::schedule::group_editor::GroupOutcome;
        use crate::schedule::module::SchedRow;
        let mut s = state_with_bookmark();
        // A new Record job: the Group row's picker offers the conversion.
        s.schedule_request(SchedRequest::Add);
        s.popup_confirm();
        let ed = s.sched_editor.as_mut().unwrap();
        ed.select_field(SchedEditorField::Group);
        let o = ed.enter();
        s.sched_editor_outcome(o);
        let items = s.popup.as_ref().unwrap().items.clone();
        assert_eq!(items, vec!["(none)", "Convert to a new group…"]);
        s.popup.as_mut().unwrap().down();
        s.popup_confirm();
        // Saved, in a group named after it with its times, the group's
        // editor open to rename it.
        assert!(s.sched_editor.is_none());
        let g = s.schedule.groups()[0].clone();
        assert_eq!(g.name, "NAVTEX");
        assert_eq!((g.window.start, g.window.end, g.has_end), (600, 630, true));
        let j = &s.schedule.jobs()[0];
        assert_eq!((j.group, j.window.start), (Some(g.id), 600));
        let ged = s.sched_group_editor.as_ref().expect("the group's editor");
        assert_eq!(ged.original, Some(g.id));
        assert_eq!(ged.members.len(), 1);
        s.sched_group_outcome(GroupOutcome::Cancel);
        assert_eq!(
            s.schedule.rows(),
            vec![SchedRow::Group(g.id), SchedRow::Job(0, true)]
        );
        // A second job, Tune only: by the button, a unique name, no end.
        s.schedule_request(SchedRequest::Add);
        s.popup_confirm();
        let ed = s.sched_editor.as_mut().unwrap();
        ed.action = JobAction::Tune;
        assert!(ed.can_convert());
        let o = ed.convert();
        s.sched_editor_outcome(o);
        let g2 = s.schedule.groups().iter().find(|x| x.id != g.id).unwrap();
        assert_eq!((g2.name.as_str(), g2.has_end), ("NAVTEX 2", false));
        s.sched_group_outcome(GroupOutcome::Cancel);
        // A job already in a group is not converted.
        s.schedule_request(SchedRequest::Edit(1));
        let ed = s.sched_editor.as_ref().unwrap();
        assert!(ed.group.is_some() && !ed.can_convert());
        // A job the editor refuses is not converted either.
        s.sched_editor_outcome(SchedEditorOutcome::Cancel);
        s.schedule_request(SchedRequest::Add);
        s.popup_confirm();
        let ed = s.sched_editor.as_mut().unwrap();
        ed.record_native = false;
        let o = ed.convert();
        s.sched_editor_outcome(o);
        assert!(s.sched_editor.as_ref().unwrap().error.is_some());
        assert_eq!(s.schedule.groups().len(), 2);
    }
}
