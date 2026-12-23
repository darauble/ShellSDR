//! The scheduler state machine (pure, level-triggered).
//!
//! Every UI tick (`AppState::schedule_tick`) passes in the wall clock and the
//! two desired-state switches the app already has (source Running, VFO
//! recording), and gets back effects to apply to them. The engine and
//! recorder reconcilers in `ui::run` then make the hardware follow, exactly as
//! for a user's own clicks. Nothing is armed for later: each tick asks "which
//! occurrence is open now?", so a restart or crash inside a window resumes the
//! recording (in a new file), and a clock jump (NTP sync on a Pi with no RTC)
//! simply changes the answer.
//!
//! Rules (1.0.0: per VFO, spec 37.7):
//! - One job records at a time on a VFO; jobs on different VFOs run
//!   together. Among a VFO's open occurrences the earliest start wins (list
//!   order breaks ties); the others wait and start when it ends if their
//!   window is still open. Overlapping enabled jobs of a VFO are flagged in
//!   the UI ([`Scheduler::conflicts`]). A job whose VFO does not exist never
//!   fires.
//! - The center is shared: a job may move it only when every VFO recording
//!   (a job's or the user's) stays in span (the app's fit test, given to
//!   [`Scheduler::tick_with`]); a Record job waits, a Tune job is missed.
//! - A "Tune only" job has no end: it tunes once, in its start minute, and
//!   holds nothing (no slot, no overlap, no source ownership), so a Record
//!   job may start in the same minute (after it). With "Auto start/stop" it
//!   starts a stopped source and leaves it running for the user. It never
//!   retunes a recording (a job's or the user's): then it is missed.
//! - A "Turn off" job (0.4.38) fires as a Tune only job does, once in its
//!   start minute, and switches its VFO off ([`Effect::TurnOff`]). It never
//!   moves the center or starts the source, and never stops a recording:
//!   while its VFO records (a job's or the user's) it does nothing. Of
//!   several Tune only and Turn off jobs of a VFO in one minute the last in
//!   list order wins.
//! - Source ownership: with "Auto start/stop" on, a job that finds the source
//!   stopped starts it and the scheduler owns it; when no job runs any more it
//!   stops only a source it owns. A source the user started is never stopped.
//! - The user wins: stopping the recording or the source while a job runs
//!   skips that occurrence (until its window ends). A recording the user
//!   started by hand is never interrupted: a due job waits for it to end.
//! - An engine start failure (the source stops while the job still wants to
//!   record) is retried every [`RETRY_SECS`] while the window is open.
//! - A "Once" job switches itself off when its occurrence ends or is skipped.
//! - "Then" (0.4.11): a Record job whose window ends leaves the radio on
//!   its [`After`] target, the Tune only job that fired last before it
//!   started or a chosen job's tuning ([`Effect::Then`]). Not when the user
//!   stopped it, the scheduler was switched off, or another job starts at
//!   that tick (a Tune job of the same minute or the next Record job wins).
//!   The source keeps running: it is the user's from then on.
//! - Groups (0.6.5-b, spec 64): a job in a group fires with the group's
//!   window and repeat (kept as copies in the job) and only while the
//!   group is switched on. The group's Then applies to its Record jobs; a
//!   Then naming a group (or a previous Tune job in a group) applies the
//!   tunings of all its jobs, in order, on VFOs that do not record. Jobs
//!   due at one tick start in list order across VFOs (a group's order). A
//!   Once group switches itself off when its occurrence is over.
//! - Run Now (0.6.16-b, spec 68.2): the user starts a job or a group's
//!   jobs at once ([`Scheduler::run_now`]), switched on or not. A Record
//!   job records from now for the length of its window, a Tune only or
//!   Turn off job fires at the next tick. Such a run goes before the
//!   scheduled ones of its VFO (a running one is stopped, its occurrence
//!   skipped), starts the source whatever "Auto start/stop" says, and
//!   leaves a Once job on. Its Then applies when it ends. A recording the
//!   user started by hand still is never interrupted.
//! - The master switch (`enabled`, the module's [On]/[Off]) keeps everything
//!   from firing, e.g. while the user listens. Switching it off during a job
//!   stops the recording and skips that occurrence; the source keeps running
//!   and becomes the user's (they are evidently at the radio).

use super::group::Group;
use super::job::{After, Job, JobAction, MASTER, own_lane_job};
use super::window::clock_valid;

/// Seconds between attempts to restart a source that failed to start.
pub const RETRY_SECS: u64 = 10;

/// What the app reports to a tick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inputs {
    /// Wall clock, seconds since the Unix epoch.
    pub now: u64,
    /// The source is (wanted) running.
    pub running: bool,
    /// The VFOs whose recording switch is on, by name.
    pub recording: Vec<String>,
    /// The VFOs that exist: a job on another one never fires (1.0.0). A
    /// job's own VFO goes by its lane (`(own) <id>`), in `recording` too.
    pub vfos: Vec<String>,
    /// How many more VFOs may be made (for jobs with a VFO of their own).
    pub free: usize,
}

impl Inputs {
    /// One VFO, Master (as before 1.0.0).
    pub fn one(now: u64, running: bool, recording: bool) -> Self {
        Self {
            now,
            running,
            recording: if recording {
                vec![MASTER.to_string()]
            } else {
                Vec::new()
            },
            vfos: vec![MASTER.to_string()],
            free: 3,
        }
    }

    fn records(&self, vfo: &str) -> bool {
        self.recording.iter().any(|v| v == vfo)
    }

    /// Whether lane `vfo` can run: its VFO exists, or it is a job's own
    /// (made when it starts).
    fn has(&self, vfo: &str) -> bool {
        own_lane_job(vfo).is_some() || self.vfos.iter().any(|v| v == vfo)
    }
}

/// A VFO the center is held for while a job wants to move it (spec 37.7):
/// its name, and the Record job running on it (None: the user records).
pub type Held = (String, Option<String>);

/// What a tick asks the app to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    /// Start the source (set Running).
    StartSource,
    /// Stop the source (set Stopped).
    StopSource,
    /// Tune the job's VFO to its bookmark and switch recording on.
    StartJob(Job),
    /// The job on this VFO ended: switch its recording off (a Record job)
    /// and undo its mute.
    StopJob(JobAction, String),
    /// A Record job ended (named): tune to the job's bookmark on that
    /// job's own VFO, as Tune only does (0.4.11).
    Then(Job, String),
    /// A Tune only job could not fire in its minute: the center it needs is
    /// held (the reason).
    Missed(Job, String),
    /// A Turn off job fired: switch its VFO off (0.4.38).
    TurnOff(Job),
}

/// What [`Scheduler::resume`] restores (one per VFO).
#[derive(Debug, Clone, PartialEq)]
pub struct Resumed {
    /// Its tuning is applied (never its recording).
    pub job: Job,
    /// When it was set: the Tune job's start, or the end of the job it was
    /// set after.
    pub at: u64,
    /// The Record job it was set after, if any.
    pub after: Option<String>,
}

/// Why a due job is not recording.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Wait {
    /// A recording the user started on its VFO is in progress.
    ManualRecording,
    /// The source is stopped and Auto start/stop is off.
    SourceStopped,
    /// Another job holds its VFO.
    OtherJob,
    /// The source failed to start; retrying at this second.
    Retry(u64),
    /// Starting it would move the center away from a VFO that records
    /// (the reason, `0600 Weather on 3 Fax`).
    CenterHeld(String),
    /// A job with a VFO of its own: all VFOs are in use.
    NoFreeVfo,
}

/// A job's state for the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// Switched off.
    Off,
    /// Its VFO type is not in this build (or unavailable): it never fires.
    Unavailable,
    /// Its VFO does not exist (removed): it never fires.
    VfoGone,
    /// The whole scheduler is switched off.
    SchedulerOff,
    /// The system clock is not set: nothing fires.
    ClockNotSet,
    /// Recording the occurrence that
    /// ends at this second.
    Active { until: u64 },
    /// Due (window open) but held back.
    Waiting { why: Wait, until: u64 },
    /// The user stopped this occurrence; it ends at this second.
    Skipped { until: u64 },
    /// Not due; the next occurrence starts at this second (None = never).
    Idle { next: Option<u64> },
}

/// An occurrence being recorded (one per VFO).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Running {
    job_id: u64,
    occ: u64,
    /// Kept here so a deleted job can still be stopped correctly.
    action: JobAction,
    vfo: String,
    name: String,
    /// Started with Run Now: a Once job stays on after it.
    forced: bool,
}

/// Scheduled jobs plus the scheduler's runtime state.
#[derive(Debug, Clone, PartialEq)]
pub struct Scheduler {
    /// Master switch: when off, no job fires.
    pub enabled: bool,
    pub jobs: Vec<Job>,
    /// The groups of the jobs (0.6.5-b, spec 64).
    pub groups: Vec<Group>,
    /// Start the source for a job and stop it afterwards.
    pub auto_source: bool,
    current: Vec<Running>,
    owns_source: bool,
    /// Occurrences (job id, start) the user stopped.
    skipped: Vec<(u64, u64)>,
    /// When to retry a source that failed to start.
    retry_at: Option<u64>,
    /// Tune-only occurrences (job id, start) that fired.
    fired: Vec<(u64, u64)>,
    /// Due Record jobs held back by the center at the last tick (job id,
    /// why).
    held: Vec<(u64, String)>,
    /// Due jobs with a VFO of their own that found no free VFO at the last
    /// tick.
    no_vfo: Vec<u64>,
    /// Occurrences (group id, start) of Once groups seen open: the group
    /// switches itself off when one is over.
    group_seen: Vec<(u64, u64)>,
    /// Occurrences (job id, start) the user started with Run Now: open
    /// for the length of the job's window from the start.
    forced: Vec<(u64, u64)>,
    /// Jobs changed by the scheduler itself (a Once job switched off).
    dirty: bool,
}

impl Default for Scheduler {
    fn default() -> Self {
        Self {
            enabled: true,
            jobs: Vec::new(),
            groups: Vec::new(),
            auto_source: true,
            current: Vec::new(),
            owns_source: false,
            skipped: Vec::new(),
            retry_at: None,
            fired: Vec::new(),
            held: Vec::new(),
            no_vfo: Vec::new(),
            group_seen: Vec::new(),
            forced: Vec::new(),
            dirty: false,
        }
    }
}

impl Scheduler {
    pub fn new(jobs: Vec<Job>, auto_source: bool) -> Self {
        Self {
            jobs,
            auto_source,
            ..Self::default()
        }
    }

    /// The id of a job being recorded, if any (the first one).
    pub fn current_job(&self) -> Option<u64> {
        self.current.first().map(|r| r.job_id)
    }

    /// The ids of the jobs being recorded, one per VFO.
    pub fn current_jobs(&self) -> Vec<u64> {
        self.current.iter().map(|r| r.job_id).collect()
    }

    /// The id of the job recording on VFO (lane) `vfo`.
    pub fn current_on(&self, vfo: &str) -> Option<u64> {
        self.current.iter().find(|r| r.vfo == vfo).map(|r| r.job_id)
    }

    /// The user stopped job `job_id`'s run (removing its own VFO): skip the
    /// occurrence (the user wins, 9b). Whether it was running.
    pub fn stop_job(&mut self, job_id: u64) -> bool {
        let Some(r) = self.current.iter().find(|r| r.job_id == job_id).cloned() else {
            return false;
        };
        self.current.retain(|c| c.job_id != job_id);
        self.skipped.push((r.job_id, r.occ));
        self.finish(r.job_id);
        true
    }

    /// Whether the scheduler started the running source.
    pub fn owns_source(&self) -> bool {
        self.owns_source
    }

    /// Whether the scheduler changed the jobs (to be saved). Clears the flag.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// An id not used by any job or group.
    pub fn next_id(&self) -> u64 {
        self.jobs
            .iter()
            .map(|j| j.id)
            .chain(self.groups.iter().map(|g| g.id))
            .max()
            .map_or(1, |m| m + 1)
    }

    fn job(&self, id: u64) -> Option<&Job> {
        self.jobs.iter().find(|j| j.id == id)
    }

    /// Whether `job` may fire: switched on, its type usable, its group (if
    /// any) switched on.
    pub fn fires(&self, job: &Job) -> bool {
        super::group::fires(job, &self.groups)
    }

    /// What `job` leaves the radio on when it ends (its group's Then in a
    /// group).
    pub fn after_of(&self, job: &Job) -> After {
        super::group::after_of(job, &self.groups)
    }

    /// A VFO was renamed: its jobs follow (spec 37.7).
    pub fn rename_vfo(&mut self, old: &str, new: &str) {
        for j in self.jobs.iter_mut().filter(|j| j.vfo == old) {
            j.vfo = new.to_string();
            self.dirty = true;
        }
        for r in self.current.iter_mut().filter(|r| r.vfo == old) {
            r.vfo = new.to_string();
        }
    }

    /// The open occurrence of an enabled Record job at `now`, or of one
    /// started with Run Now (Tune jobs hold no window: see
    /// [`Self::tune_due`]).
    fn open(&self, job: &Job, now: u64) -> Option<u64> {
        if !job.records() {
            return None;
        }
        if let Some(occ) = self.forced_open(job, now) {
            return Some(occ);
        }
        if !self.fires(job) {
            return None;
        }
        job.window.occurrence_at(now)
    }

    /// The Run Now occurrence of Record job `job` open at `now`.
    fn forced_open(&self, job: &Job, now: u64) -> Option<u64> {
        self.forced
            .iter()
            .find(|&&(id, s)| id == job.id && now < job.window.end_of(s))
            .map(|&(_, s)| s)
            .filter(|_| runnable(job))
    }

    fn is_forced(&self, job: &Job, occ: u64) -> bool {
        self.forced.contains(&(job.id, occ))
    }

    /// Run Now (spec 68.2): start jobs `ids` at `now`, in that order. A
    /// Record job without a length, or of a type this build lacks, is
    /// passed over. A job that already runs goes on. What runs on the VFOs
    /// of the Record jobs is stopped (its occurrence skipped): the effects
    /// to apply now. The jobs start at the next tick. Returns the effects
    /// and the jobs taken.
    pub fn run_now(&mut self, ids: &[u64], now: u64) -> (Vec<Effect>, Vec<u64>) {
        let mut fx = Vec::new();
        let mut taken = Vec::new();
        if !self.enabled || !clock_valid(now) {
            return (fx, taken);
        }
        for &id in ids {
            let Some(job) = self.job(id).cloned() else {
                continue;
            };
            if !runnable(&job) || (job.records() && job.window.duration_min() <= 0) {
                continue;
            }
            taken.push(id);
            if self.current.iter().any(|r| r.job_id == id) {
                continue;
            }
            self.skipped.retain(|&(j, _)| j != id);
            self.fired.retain(|&(j, _)| j != id);
            self.forced.retain(|&(j, _)| j != id);
            self.forced.push((id, now));
            if !job.records() {
                continue;
            }
            // the VFO's running job gives way (the user wins)
            let lane = job.lane();
            for r in self.current.clone() {
                if r.vfo == lane && !ids.contains(&r.job_id) {
                    fx.push(Effect::StopJob(r.action, r.vfo.clone()));
                    self.current.retain(|c| c.vfo != lane);
                    self.skipped.push((r.job_id, r.occ));
                    if !r.forced {
                        self.finish(r.job_id);
                    }
                }
            }
        }
        (fx, taken)
    }

    fn is_skipped(&self, job: &Job, occ: u64) -> bool {
        self.skipped.contains(&(job.id, occ))
    }

    /// The due job to start next on VFO `vfo`: open, not skipped; earliest
    /// start first, then list order.
    fn due_on(&self, vfo: &str, now: u64) -> Option<(usize, u64)> {
        self.jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.lane() == vfo)
            .filter_map(|(i, j)| self.open(j, now).map(|occ| (i, occ)))
            .filter(|&(i, occ)| !self.is_skipped(&self.jobs[i], occ))
            // a Run Now occurrence first
            .min_by_key(|&(i, occ)| (!self.is_forced(&self.jobs[i], occ), occ, i))
    }

    /// Enabled Tune jobs on `vfo` in their start minute that have not
    /// fired: (index, occurrence start), in list order.
    /// Run Now's Tune and Turn off jobs too (their minute from the press).
    fn tune_due(&self, vfo: &str, now: u64) -> Vec<(usize, u64)> {
        self.jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.lane() == vfo && !j.records())
            .filter_map(|(i, j)| {
                let forced = self
                    .forced
                    .iter()
                    .find(|&&(id, s)| id == j.id && now < s + 60 && runnable(j))
                    .map(|&(_, s)| s);
                let due = || {
                    self.fires(j)
                        .then(|| j.fire_window().occurrence_at(now))
                        .flatten()
                };
                forced.or_else(due).map(|o| (i, o))
            })
            .filter(|&(i, o)| !self.fired.contains(&(self.jobs[i].id, o)))
            .collect()
    }

    /// The VFOs the jobs name, in list order, each once.
    fn lanes(&self) -> Vec<String> {
        let mut v: Vec<String> = Vec::new();
        for j in &self.jobs {
            let lane = j.lane();
            if !v.contains(&lane) {
                v.push(lane);
            }
        }
        v
    }

    /// The job `job` (whose occurrence started at `occ`) leaves the radio
    /// on: the Tune only job of the same VFO that fired last at or before
    /// `occ`, or the chosen job (not itself; its type usable). The first of
    /// [`Self::then_targets`].
    pub fn then_target(&self, job: &Job, occ: u64) -> Option<Job> {
        self.then_targets(job, occ).into_iter().next()
    }

    /// What `job` leaves the radio on, in order: one job, or a group's jobs
    /// (spec 64: a Then naming a group, or a previous Tune job in a group,
    /// applies the group's jobs that tune; not `job` itself, not a Turn off
    /// job, not a job of a type this build lacks).
    pub fn then_targets(&self, job: &Job, occ: u64) -> Vec<Job> {
        let usable = |j: &&Job| j.id != job.id && !j.turns_off() && j.tuning.usable();
        let group = |gid: u64| -> Vec<Job> {
            self.jobs
                .iter()
                .filter(|j| j.group == Some(gid) && j.enabled)
                .filter(usable)
                .cloned()
                .collect()
        };
        match self.after_of(job) {
            After::None => Vec::new(),
            After::PrevTune => {
                let prev = self
                    .jobs
                    .iter()
                    .filter(|j| j.vfo == job.vfo && self.fires(j) && j.tunes())
                    .filter_map(|j| j.fire_window().last_start_at_or_before(occ).map(|s| (j, s)))
                    .max_by_key(|(_, s)| *s)
                    .map(|(j, _)| j);
                match prev {
                    Some(p) if p.group.is_some() && p.group != job.group => {
                        group(p.group.unwrap_or_default())
                    }
                    Some(p) => vec![p.clone()],
                    None => Vec::new(),
                }
            }
            After::Job(id) if self.groups.iter().any(|g| g.id == id) => group(id),
            After::Job(id) => self
                .jobs
                .iter()
                .filter(|j| j.id == id)
                .filter(usable)
                .cloned()
                .collect(),
        }
    }

    /// An occurrence is over: a Once job switches itself off (a job in a
    /// group: the group does, when its occurrence is over).
    fn finish(&mut self, job_id: u64) {
        if let Some(j) = self.jobs.iter_mut().find(|j| j.id == job_id)
            && j.group.is_none()
            && j.repeat == super::job::Repeat::Once
            && j.enabled
        {
            j.enabled = false;
            self.dirty = true;
        }
    }

    /// The scheduler was switched on, or its list activated (0.3.0): the
    /// user wants the current jobs back. Skipped occurrences are forgotten
    /// (an open Record job starts again at the next tick, in a new file)
    /// and, for each VFO with no Record job open, the tuning the scheduler
    /// set last on it (within a week) is returned to be applied again: the
    /// Tune job that fired last, or the "Then" target of a Record job that
    /// ended later (0.4.11). A Tune job wins a tie with an end, as it does
    /// at a tick; the last in list order wins among Tune jobs.
    pub fn resume(&mut self, now: u64) -> Vec<Resumed> {
        self.skipped.clear();
        self.retry_at = None;
        if !self.enabled || !clock_valid(now) {
            return Vec::new();
        }
        let mut out = Vec::new();
        for lane in self.lanes() {
            if self.due_on(&lane, now).is_some() {
                continue;
            }
            // Turn off jobs take part: the VFO is left as it is after one.
            let tunes = self
                .jobs
                .iter()
                .filter(|j| j.lane() == lane && self.fires(j) && !j.records())
                .filter_map(|j| j.fire_window().last_start_at_or_before(now).map(|s| (j, s)))
                .map(|(j, s)| (s, 1, Some(j.clone()), None));
            let ends = self
                .jobs
                .iter()
                .filter(|j| {
                    j.lane() == lane
                        && self.fires(j)
                        && j.records()
                        && self.after_of(j) != After::None
                })
                .filter_map(|j| {
                    let occ = j.window.last_start_at_or_before(now)?;
                    let end = j.window.end_of(occ);
                    // this VFO's target (a group's: the one on this VFO)
                    let targets = self.then_targets(j, occ);
                    let t = targets
                        .iter()
                        .find(|t| t.lane() == lane)
                        .or(targets.first())
                        .cloned();
                    (end <= now).then(|| (end, 0, t, Some(j.name().to_string())))
                });
            let Some((at, kind, Some(job), after)) =
                tunes.chain(ends).max_by_key(|(t, k, ..)| (*t, *k))
            else {
                continue;
            };
            if job.turns_off() {
                continue;
            }
            if kind == 1 {
                // Its own minute must not fire it a second time.
                self.fired.push((job.id, at));
            }
            out.push(Resumed { job, at, after });
        }
        out
    }

    /// One scheduler step with nothing holding the center (one VFO).
    pub fn tick(&mut self, inp: Inputs) -> Vec<Effect> {
        self.tick_with(&inp, &|_, _| None)
    }

    /// One scheduler step. See the module docs for the rules. `held`
    /// answers whether starting a job would move the center away from one
    /// of the VFOs given (those recording on other VFOs): Some(reason).
    pub fn tick_with(
        &mut self,
        inp: &Inputs,
        held: &dyn Fn(&Job, &[Held]) -> Option<String>,
    ) -> Vec<Effect> {
        let now = inp.now;
        let mut running = inp.running;
        let mut fx = Vec::new();
        self.held.clear();
        self.no_vfo.clear();
        let mut free = inp.free;
        if !clock_valid(now) {
            return fx;
        }
        // Forget skipped occurrences whose window is over.
        let jobs = &self.jobs;
        self.skipped.retain(|&(id, occ)| {
            jobs.iter()
                .find(|j| j.id == id)
                .is_some_and(|j| now < j.window.end_of(occ))
        });
        self.fired.retain(|&(_, occ)| now < occ + 60);
        self.forced.retain(|&(id, s)| {
            jobs.iter()
                .find(|j| j.id == id)
                .is_some_and(|j| now < j.window.end_of(s).max(s + 60))
        });

        if !self.enabled {
            // Master switch off: stop the running jobs (skipping their
            // occurrences) and leave the source to the user.
            for r in std::mem::take(&mut self.current) {
                fx.push(Effect::StopJob(r.action, r.vfo.clone()));
                self.skipped.push((r.job_id, r.occ));
                if !r.forced {
                    self.finish(r.job_id);
                }
            }
            self.forced.clear();
            self.retry_at = None;
            self.owns_source = false;
            return fx;
        }

        // The VFOs recording, as the jobs end below.
        let mut recording = inp.recording.clone();
        // The running occurrences: ended, stopped by the user, or failing.
        let mut thens: Vec<(Job, String)> = Vec::new();
        let mut failing = false;
        for r in self.current.clone() {
            let still_open = inp.has(&r.vfo)
                && self.job(r.job_id).and_then(|j| self.open(j, now)) == Some(r.occ);
            // Only Record jobs run: stopped by their recording ending.
            let user_stopped = !inp.records(&r.vfo);
            if !still_open {
                fx.push(Effect::StopJob(r.action, r.vfo.clone()));
                // Its window ended (not a stop): what it leaves the radio on.
                if let Some(j) = self.job(r.job_id).filter(|_| inp.has(&r.vfo)) {
                    for t in self.then_targets(j, r.occ) {
                        // A group's jobs ending together: each target once.
                        if !thens.iter().any(|(o, _)| o.id == t.id) {
                            thens.push((t, j.name().to_string()));
                        }
                    }
                }
                // The job's own recording ends now: it is not a manual one.
                recording.retain(|v| *v != r.vfo);
                self.current.retain(|c| c.vfo != r.vfo);
                if !r.forced {
                    self.finish(r.job_id);
                }
            } else if user_stopped {
                // The user pressed Stop (recording or source), or the
                // recording could not be written: skip this occurrence.
                self.skipped.push((r.job_id, r.occ));
                self.current.retain(|c| c.vfo != r.vfo);
                if !r.forced {
                    self.finish(r.job_id);
                }
            } else if !running {
                failing = true;
            }
        }
        if failing {
            // Still recording but the source is down: it failed to start.
            if self.owns_source {
                match self.retry_at {
                    None => self.retry_at = Some(now + RETRY_SECS),
                    Some(t) if now >= t => {
                        fx.push(Effect::StartSource);
                        self.retry_at = None;
                    }
                    Some(_) => {}
                }
            }
        } else {
            self.retry_at = None;
        }
        if self.current.is_empty() && !running {
            // A source stopped by the user (or never started) is not ours.
            self.owns_source = false;
        }

        // The VFOs the center is held for, other than `lane`.
        let holders = |s: &Self, recording: &[String], lane: &str| -> Vec<Held> {
            let mut h: Vec<Held> = s
                .current
                .iter()
                .filter(|r| r.vfo != lane)
                .map(|r| (r.vfo.clone(), Some(r.name.clone())))
                .collect();
            for v in recording {
                if v != lane && !h.iter().any(|(n, _)| n == v) {
                    h.push((v.clone(), None));
                }
            }
            h
        };

        // The VFOs in the list order of the jobs due on them, so jobs
        // starting together start in list order (a group's order, spec 64).
        let mut lanes = self.lanes();
        let first_due = |s: &Self, lane: &str| -> usize {
            s.tune_due(lane, now)
                .first()
                .map(|d| d.0)
                .into_iter()
                .chain(s.due_on(lane, now).map(|d| d.0))
                .min()
                .unwrap_or(usize::MAX)
        };
        lanes.sort_by_cached_key(|l| first_due(self, l));
        for lane in lanes {
            if !inp.has(&lane) || self.current.iter().any(|r| r.vfo == lane) {
                continue;
            }
            let lane_recording = recording.contains(&lane);
            // Tune jobs first, so a Record job of the same minute follows.
            // They never retune a recording.
            let tunes = if lane_recording {
                Vec::new()
            } else {
                self.tune_due(&lane, now)
            };
            for (n, &(i, occ)) in tunes.iter().enumerate() {
                let job = self.jobs[i].clone();
                let forced = self.is_forced(&job, occ);
                self.fired.push((job.id, occ));
                // Several in one minute: only the last one's tuning would
                // stay, so only that one tunes.
                if n + 1 == tunes.len() {
                    if job.turns_off() {
                        fx.push(Effect::TurnOff(job.clone()));
                    } else if let Some(why) = held(&job, &holders(self, &recording, &lane)) {
                        fx.push(Effect::Missed(job.clone(), why));
                    } else {
                        if !running && (self.auto_source || forced) {
                            fx.push(Effect::StartSource);
                            running = true;
                        }
                        // Tuned in: the source is the user's from now on.
                        self.owns_source = false;
                        fx.push(Effect::StartJob(job.clone()));
                    }
                }
                if !forced {
                    self.finish(job.id);
                }
            }
            if let Some((i, occ)) = self.due_on(&lane, now) {
                let forced = self.is_forced(&self.jobs[i], occ);
                let can_start = !lane_recording && (running || self.auto_source || forced);
                if !can_start {
                    continue;
                }
                let job = self.jobs[i].clone();
                if job.is_own() && free == 0 {
                    self.no_vfo.push(job.id);
                    continue;
                }
                if let Some(why) = held(&job, &holders(self, &recording, &lane)) {
                    self.held.push((job.id, why));
                    continue;
                }
                if job.is_own() {
                    free -= 1;
                }
                if !running {
                    fx.push(Effect::StartSource);
                    self.owns_source = true;
                    running = true;
                }
                self.current.push(Running {
                    job_id: job.id,
                    occ,
                    action: job.action,
                    vfo: lane.clone(),
                    name: job.name().to_string(),
                    forced,
                });
                recording.push(lane.clone());
                fx.push(Effect::StartJob(job));
            }
        }

        // "Then", unless another job started on its VFO at this tick.
        for (target, after) in thens {
            let started_there = fx
                .iter()
                .any(|e| matches!(e, Effect::StartJob(j) if j.lane() == target.lane()));
            // Never retune a VFO that records (a group's other VFOs).
            let busy = recording.contains(&target.lane()) || target.is_own();
            if !started_there && !busy && inp.has(&target.lane()) {
                // Tuned in: the source is the user's from now on.
                self.owns_source = false;
                fx.push(Effect::Then(target, after));
            }
        }

        self.track_once_groups(now);

        // Release a source the scheduler started once no job needs it. A
        // recording the user started on it makes it the user's.
        if self.current.is_empty() && self.owns_source && running {
            self.owns_source = false;
            if recording.is_empty() {
                fx.push(Effect::StopSource);
            }
        }
        fx
    }

    /// A Once group switches itself off when an occurrence it was seen in
    /// is over (spec 64).
    fn track_once_groups(&mut self, now: u64) {
        for g in &self.groups {
            if g.enabled
                && g.repeat == super::job::Repeat::Once
                && let Some(occ) = g.fire_window().occurrence_at(now)
                && !self.group_seen.contains(&(g.id, occ))
            {
                self.group_seen.push((g.id, occ));
            }
        }
        let mut over = Vec::new();
        self.group_seen.retain(|&(id, occ)| {
            let Some(g) = self.groups.iter().find(|g| g.id == id) else {
                return false;
            };
            let done = now >= g.fire_window().end_of(occ);
            if done {
                over.push(id);
            }
            !done
        });
        for g in self.groups.iter_mut().filter(|g| over.contains(&g.id)) {
            if g.enabled {
                g.enabled = false;
                self.dirty = true;
            }
        }
    }

    /// The state of job `idx` at `inp.now` for display, given the app's
    /// switches.
    pub fn job_state(&self, idx: usize, inp: &Inputs) -> JobState {
        let Some(job) = self.jobs.get(idx) else {
            return JobState::Idle { next: None };
        };
        let forced = self.forced_open(job, inp.now).is_some();
        if !forced && (!job.enabled || !self.fires(job) && job.can_fire()) {
            return JobState::Off;
        }
        if !forced && !job.can_fire() {
            return JobState::Unavailable;
        }
        if !inp.has(&job.lane()) {
            return JobState::VfoGone;
        }
        if !self.enabled {
            return JobState::SchedulerOff;
        }
        if !clock_valid(inp.now) {
            return JobState::ClockNotSet;
        }
        if !job.records() {
            return JobState::Idle {
                next: job.fire_window().next_start_after(inp.now),
            };
        }
        let Some(occ) = self.open(job, inp.now) else {
            return JobState::Idle {
                next: job.window.next_start_after(inp.now),
            };
        };
        let until = job.window.end_of(occ);
        if self
            .current
            .iter()
            .any(|r| r.job_id == job.id && r.occ == occ)
        {
            if !inp.running
                && let Some(t) = self.retry_at
            {
                return JobState::Waiting {
                    why: Wait::Retry(t),
                    until,
                };
            }
            return JobState::Active { until };
        }
        if self.is_skipped(job, occ) {
            return JobState::Skipped { until };
        }
        let lane = job.lane();
        let lane_busy = self.current.iter().any(|r| r.vfo == lane);
        let why = if lane_busy || self.due_on(&lane, inp.now).map(|d| d.0) != Some(idx) {
            Wait::OtherJob
        } else if self.no_vfo.contains(&job.id) {
            Wait::NoFreeVfo
        } else if let Some((_, w)) = self.held.iter().find(|(id, _)| *id == job.id) {
            Wait::CenterHeld(w.clone())
        } else if inp.records(&lane) {
            Wait::ManualRecording
        } else {
            Wait::SourceStopped
        };
        JobState::Waiting { why, until }
    }

    /// Whether enabled Record job `idx` overlaps another enabled Record job
    /// on the same VFO in time (one runs at a time on a VFO, so one of
    /// them would wait). Tune jobs hold no time.
    pub fn conflicts(&self, idx: usize) -> bool {
        let active = |j: &&Job| self.fires(j) && j.records();
        let Some(a) = self.jobs.get(idx).filter(active) else {
            return false;
        };
        self.jobs.iter().enumerate().any(|(i, b)| {
            i != idx && active(&b) && b.lane() == a.lane() && a.window.overlaps(&b.window)
        })
    }

    /// The next job start strictly after `now` among enabled jobs: (index,
    /// start second).
    pub fn next_start(&self, now: u64) -> Option<(usize, u64)> {
        self.jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| self.fires(j))
            .filter_map(|(i, j)| j.fire_window().next_start_after(now).map(|t| (i, t)))
            .min_by_key(|&(i, t)| (t, i))
    }
}

/// Whether `job` can run at all, switched on or not: its type is in this
/// build (a Turn off job needs none).
fn runnable(job: &Job) -> bool {
    job.turns_off() || job.tuning.usable()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::job::{BookmarkRef, Repeat};
    use crate::schedule::window::Window;

    /// 2026-11-09 (a Monday) 00:00 UTC.
    const MON: u64 = 1_794_182_400;
    const H: u64 = 3_600;
    const M: u64 = 60;

    fn job(id: u64, start: u16, end: u16) -> Job {
        Job {
            id,
            bookmark: BookmarkRef {
                list: "General".into(),
                name: format!("job{id}"),
            },
            window: Window::new(start, end, [true; 7]),
            ..Job::default()
        }
    }

    /// Drives a scheduler against a model of the app's two switches, applying
    /// effects the way `AppState` does.
    struct Sim {
        s: Scheduler,
        running: bool,
        recording: bool,
        started: Vec<u64>,
    }

    impl Sim {
        fn new(jobs: Vec<Job>, auto: bool) -> Self {
            Self {
                s: Scheduler::new(jobs, auto),
                running: false,
                recording: false,
                started: Vec::new(),
            }
        }

        fn tick(&mut self, now: u64) -> Vec<Effect> {
            let fx = self.s.tick(Inputs::one(now, self.running, self.recording));
            for e in &fx {
                match e {
                    Effect::StartSource => self.running = true,
                    Effect::StopSource => self.running = false,
                    Effect::StartJob(j) => {
                        if j.records() {
                            self.recording = true;
                        }
                        self.started.push(j.id);
                    }
                    Effect::StopJob(a, _) => {
                        if *a == JobAction::Record {
                            self.recording = false;
                        }
                    }
                    Effect::Then(j, _) => self.started.push(j.id),
                    Effect::Missed(..) | Effect::TurnOff(_) => {}
                }
            }
            fx
        }

        fn state(&self, idx: usize, now: u64) -> JobState {
            self.s
                .job_state(idx, &Inputs::one(now, self.running, self.recording))
        }
    }

    fn on(mut j: Job, vfo: &str) -> Job {
        j.vfo = vfo.into();
        j
    }

    fn inputs(now: u64, running: bool, recording: &[&str]) -> Inputs {
        Inputs {
            now,
            running,
            recording: recording.iter().map(|v| v.to_string()).collect(),
            vfos: vec!["Master".into(), "B".into()],
            free: 2,
        }
    }

    fn started(fx: &[Effect]) -> Vec<(u64, String)> {
        fx.iter()
            .filter_map(|e| match e {
                Effect::StartJob(j) => Some((j.id, j.vfo.clone())),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn run_now_records_for_the_jobs_length_and_leaves_a_once_job_on() {
        let mut j = job(1, 600, 630);
        j.repeat = Repeat::Once;
        j.enabled = false; // switched off: Run Now runs it all the same
        let mut s = Scheduler::new(vec![j], false);
        let now = MON + 12 * H;
        assert!(s.tick(inputs(now, false, &[])).is_empty(), "not due");
        let (fx, taken) = s.run_now(&[1], now);
        assert!(fx.is_empty());
        assert_eq!(taken, vec![1]);
        // without Auto start/stop it starts the source all the same
        let fx = s.tick(inputs(now + 1, false, &[]));
        assert_eq!(fx[0], Effect::StartSource);
        assert_eq!(started(&fx), vec![(1, "Master".into())]);
        assert_eq!(
            s.job_state(0, &inputs(now + 2, true, &["Master"])),
            JobState::Active {
                until: now + 30 * M
            }
        );
        assert!(s.tick(inputs(now + 29 * M, true, &["Master"])).is_empty());
        let fx = s.tick(inputs(now + 30 * M, true, &["Master"]));
        assert!(fx.contains(&Effect::StopJob(JobAction::Record, "Master".into())));
        assert!(fx.contains(&Effect::StopSource), "the source it started");
        assert!(!s.jobs[0].enabled, "as it was");
        assert!(!s.take_dirty(), "a Once job is not used up");
        // and it does not run again
        assert!(started(&s.tick(inputs(now + 31 * M, false, &[]))).is_empty());
    }

    #[test]
    fn run_now_takes_the_vfo_from_a_running_job_and_a_stop_skips_it() {
        let mut s = Scheduler::new(vec![job(1, 600, 800), job(2, 1200, 1300)], true);
        let now = MON + 6 * H;
        assert_eq!(
            started(&s.tick(inputs(now, false, &[]))),
            vec![(1, "Master".into())]
        );
        let (fx, _) = s.run_now(&[2], now + M);
        assert_eq!(
            fx,
            vec![Effect::StopJob(JobAction::Record, "Master".into())]
        );
        assert!(matches!(
            s.job_state(0, &inputs(now + M, true, &[])),
            JobState::Skipped { .. }
        ));
        assert_eq!(
            started(&s.tick(inputs(now + M + 1, true, &[]))),
            vec![(2, "Master".into())]
        );
        // the user stops it: skipped, job 1 stays skipped too
        assert!(
            s.tick(inputs(now + 2 * M, true, &[]))
                .iter()
                .all(|e| !matches!(e, Effect::StartJob(_)))
        );
        assert!(matches!(
            s.job_state(1, &inputs(now + 2 * M, true, &[])),
            JobState::Skipped { .. }
        ));
        // a job already running goes on
        let mut s = Scheduler::new(vec![job(1, 600, 800)], true);
        s.tick(inputs(now, false, &[]));
        let (fx, taken) = s.run_now(&[1], now + M);
        assert!(fx.is_empty() && taken == vec![1]);
        assert!(s.tick(inputs(now + M, true, &["Master"])).is_empty());
    }

    #[test]
    fn run_now_tunes_a_groups_jobs_in_order_once() {
        let mut t1 = on(job(1, 600, 600), "B");
        t1.action = JobAction::Tune;
        let mut t2 = job(2, 600, 600);
        t2.action = JobAction::Tune;
        let mut off = on(job(3, 600, 600), "B");
        off.action = JobAction::Off;
        let mut s = Scheduler::new(vec![t1, t2, off, job(4, 600, 600)], true);
        let now = MON + 12 * H;
        let (_, taken) = s.run_now(&[2, 1, 4], now);
        assert_eq!(taken, vec![2, 1], "no length: passed over");
        let fx = s.tick(inputs(now, true, &[]));
        assert_eq!(started(&fx), vec![(1, "B".into()), (2, "Master".into())]);
        assert!(
            started(&s.tick(inputs(now + 10, true, &[]))).is_empty(),
            "once"
        );
        let (_, taken) = s.run_now(&[3], now + 20);
        assert_eq!(taken, vec![3]);
        let fx = s.tick(inputs(now + 21, true, &[]));
        assert!(matches!(&fx[..], [Effect::TurnOff(j)] if j.id == 3));
        // the scheduler switched off: nothing runs
        s.enabled = false;
        assert!(s.run_now(&[1], now + 30).1.is_empty());
    }

    #[test]
    fn jobs_on_two_vfos_record_together_and_one_vfo_takes_one_at_a_time() {
        let mut s = Scheduler::new(
            vec![
                job(1, 600, 700),
                on(job(2, 630, 730), "B"),
                on(job(3, 600, 800), "B"),
            ],
            true,
        );
        assert!(s.conflicts(1) && s.conflicts(2), "2 and 3 share B");
        assert!(!s.conflicts(0), "Master's job overlaps only other VFOs");
        let fx = s.tick(inputs(MON + 6 * H, false, &[]));
        assert_eq!(fx[0], Effect::StartSource);
        assert_eq!(started(&fx), vec![(1, "Master".into()), (3, "B".into())]);
        assert_eq!(s.current_jobs(), vec![1, 3]);
        let rec = &["Master", "B"];
        // B's second job waits for B, Master's goes on
        assert!(s.tick(inputs(MON + 6 * H + 40 * M, true, rec)).is_empty());
        assert!(matches!(
            s.job_state(1, &inputs(MON + 6 * H + 40 * M, true, rec)),
            JobState::Waiting {
                why: Wait::OtherJob,
                ..
            }
        ));
        // Master's ends; B records on and the source stays
        let fx = s.tick(inputs(MON + 7 * H, true, rec));
        assert_eq!(
            fx,
            vec![Effect::StopJob(JobAction::Record, "Master".into())]
        );
        assert_eq!(s.current_on("B"), Some(3));
        let fx = s.tick(inputs(MON + 8 * H, true, &["B"]));
        assert_eq!(
            fx,
            vec![
                Effect::StopJob(JobAction::Record, "B".into()),
                Effect::StopSource
            ]
        );
    }

    #[test]
    fn a_manual_recording_blocks_only_its_vfo_and_a_gone_vfo_never_fires() {
        let mut s = Scheduler::new(
            vec![
                job(1, 600, 700),
                on(job(2, 600, 700), "B"),
                on(job(3, 600, 700), "Gone"),
            ],
            true,
        );
        let now = MON + 6 * H;
        let fx = s.tick(inputs(now, true, &["B"]));
        assert_eq!(started(&fx), vec![(1, "Master".into())]);
        assert!(matches!(
            s.job_state(1, &inputs(now, true, &["Master", "B"])),
            JobState::Waiting {
                why: Wait::ManualRecording,
                ..
            }
        ));
        assert_eq!(s.job_state(2, &inputs(now, true, &[])), JobState::VfoGone);
        // switching the active VFO changes nothing: the switches are by name
        assert!(s.tick(inputs(now + 60, true, &["Master", "B"])).is_empty());
        assert_eq!(s.current_on("Master"), Some(1));
    }

    #[test]
    fn the_center_held_makes_a_record_job_wait_and_a_tune_job_miss() {
        let mut t = job(3, 615, 615);
        t.action = JobAction::Tune;
        let mut s = Scheduler::new(
            vec![job(1, 600, 700), on(job(2, 610, 700), "B"), on(t, "B")],
            true,
        );
        // Any job on B would move the center away from Master's recording.
        let held = |j: &Job, h: &[Held]| -> Option<String> {
            (j.vfo == "B" && !h.is_empty()).then(|| {
                let (v, by) = &h[0];
                format!("{} on {v}", by.as_deref().unwrap_or("a recording"))
            })
        };
        let fx = s.tick_with(&inputs(MON + 6 * H, false, &[]), &held);
        assert_eq!(started(&fx), vec![(1, "Master".into())]);
        let inp = inputs(MON + 6 * H + 10 * M, true, &["Master"]);
        assert!(s.tick_with(&inp, &held).is_empty());
        assert_eq!(
            s.job_state(1, &inp),
            JobState::Waiting {
                why: Wait::CenterHeld("job1 on Master".into()),
                until: MON + 7 * H
            }
        );
        // the Tune job of 0615 is missed, once
        let inp = inputs(MON + 6 * H + 15 * M, true, &["Master"]);
        let fx = s.tick_with(&inp, &held);
        assert!(
            matches!(&fx[..], [Effect::Missed(j, why)] if j.id == 3 && why == "job1 on Master"),
            "{fx:?}"
        );
        assert!(s.tick_with(&inp, &held).is_empty());
        // Master's job stopped by the user: the hold is gone, B starts
        let fx = s.tick_with(&inputs(MON + 6 * H + 20 * M, true, &[]), &held);
        assert_eq!(started(&fx), vec![(2, "B".into())]);
    }

    #[test]
    fn then_and_resume_are_per_vfo() {
        let mut tm = job(10, 500, 500);
        tm.action = JobAction::Tune;
        let mut tb = on(job(11, 530, 530), "B");
        tb.action = JobAction::Tune;
        let mut rb = on(job(12, 600, 700), "B");
        rb.after = After::PrevTune;
        let mut s = Scheduler::new(vec![tm, tb, rb], true);
        // B's previous Tune is B's own, though Master's fired later
        let then = s.then_target(&s.jobs[2].clone(), MON + 6 * H).unwrap();
        assert_eq!(then.id, 11);
        let r = s.resume(MON + 5 * H + 40 * M);
        let got: Vec<(u64, String)> = r.iter().map(|r| (r.job.id, r.job.vfo.clone())).collect();
        assert_eq!(got, vec![(10, "Master".into()), (11, "B".into())]);
        // B's Record job open: B gets nothing back, Master its Tune
        let r = s.resume(MON + 6 * H + 10 * M);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].job.id, 10);
    }

    #[test]
    fn auto_source_starts_records_and_stops_around_the_window() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], true);
        assert!(
            sim.tick(MON + 5 * H).is_empty(),
            "nothing before the window"
        );
        let fx = sim.tick(MON + 6 * H);
        assert_eq!(fx[0], Effect::StartSource);
        assert!(matches!(&fx[1], Effect::StartJob(j) if j.id == 1));
        assert!(sim.s.owns_source());
        assert!(sim.tick(MON + 6 * H + 10 * M).is_empty(), "steady state");
        assert_eq!(
            sim.state(0, MON + 6 * H + 10 * M),
            JobState::Active {
                until: MON + 6 * H + 30 * M
            }
        );
        let fx = sim.tick(MON + 6 * H + 30 * M);
        assert_eq!(
            fx,
            vec![
                Effect::StopJob(JobAction::Record, MASTER.into()),
                Effect::StopSource
            ]
        );
        assert!(!sim.running && !sim.recording);
    }

    #[test]
    fn without_auto_source_a_due_job_waits_for_the_user_to_start() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], false);
        assert!(sim.tick(MON + 6 * H).is_empty());
        assert!(matches!(
            sim.state(0, MON + 6 * H),
            JobState::Waiting {
                why: Wait::SourceStopped,
                ..
            }
        ));
        sim.running = true; // the user presses Start
        let fx = sim.tick(MON + 6 * H + M);
        assert!(matches!(&fx[..], [Effect::StartJob(_)]));
        assert!(!sim.s.owns_source());
        let fx = sim.tick(MON + 6 * H + 30 * M);
        assert_eq!(
            fx,
            vec![Effect::StopJob(JobAction::Record, MASTER.into())],
            "the user's source keeps running"
        );
        assert!(sim.running);
    }

    #[test]
    fn a_source_the_user_started_is_never_stopped() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], true);
        sim.running = true;
        let fx = sim.tick(MON + 6 * H);
        assert!(matches!(&fx[..], [Effect::StartJob(_)]), "no StartSource");
        let fx = sim.tick(MON + 6 * H + 30 * M);
        assert_eq!(fx, vec![Effect::StopJob(JobAction::Record, MASTER.into())]);
        assert!(sim.running);
    }

    #[test]
    fn starting_mid_window_records_the_rest_of_it() {
        let mut sim = Sim::new(vec![job(1, 600, 700)], true);
        let fx = sim.tick(MON + 6 * H + 40 * M);
        assert!(fx.iter().any(|e| matches!(e, Effect::StartJob(_))));
    }

    #[test]
    fn user_stop_skips_the_occurrence_until_the_next_one() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], true);
        sim.tick(MON + 6 * H);
        // The user presses Stop on the source (which also ends recording).
        sim.running = false;
        sim.recording = false;
        assert!(sim.tick(MON + 6 * H + M).is_empty(), "not restarted");
        assert!(matches!(
            sim.state(0, MON + 6 * H + 2 * M),
            JobState::Skipped { .. }
        ));
        assert!(!sim.s.owns_source());
        // Next day it runs again.
        let fx = sim.tick(MON + 30 * H);
        assert!(fx.iter().any(|e| matches!(e, Effect::StartJob(_))));
    }

    #[test]
    fn user_stopping_only_the_recording_releases_an_owned_source() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], true);
        sim.tick(MON + 6 * H);
        sim.recording = false; // [Stop] on the recorder
        let fx = sim.tick(MON + 6 * H + M);
        assert_eq!(fx, vec![Effect::StopSource]);
    }

    #[test]
    fn a_failed_source_start_is_retried_with_a_backoff() {
        let mut sim = Sim::new(vec![job(1, 600, 700)], true);
        sim.tick(MON + 6 * H);
        sim.running = false; // engine start failed; recording stays wanted
        assert!(sim.tick(MON + 6 * H + 1).is_empty());
        assert!(matches!(
            sim.state(0, MON + 6 * H + 2),
            JobState::Waiting {
                why: Wait::Retry(_),
                ..
            }
        ));
        assert!(sim.tick(MON + 6 * H + 5).is_empty(), "backing off");
        assert_eq!(
            sim.tick(MON + 6 * H + 1 + RETRY_SECS),
            vec![Effect::StartSource]
        );
    }

    #[test]
    fn a_manual_recording_is_not_interrupted() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], true);
        sim.running = true;
        sim.recording = true; // the user is recording by hand
        assert!(sim.tick(MON + 6 * H).is_empty());
        assert!(matches!(
            sim.state(0, MON + 6 * H),
            JobState::Waiting {
                why: Wait::ManualRecording,
                ..
            }
        ));
        sim.recording = false; // the user stops
        let fx = sim.tick(MON + 6 * H + 5 * M);
        assert!(matches!(&fx[..], [Effect::StartJob(_)]));
    }

    #[test]
    fn overlapping_jobs_run_one_after_the_other() {
        // Job 2 starts first; job 1 waits and runs when job 2 ends.
        let mut sim = Sim::new(vec![job(1, 615, 700), job(2, 600, 630)], true);
        assert!(sim.s.conflicts(0) && sim.s.conflicts(1));
        sim.tick(MON + 6 * H + 20 * M);
        assert_eq!(sim.started, vec![2], "earliest start wins");
        assert!(matches!(
            sim.state(0, MON + 6 * H + 20 * M),
            JobState::Waiting {
                why: Wait::OtherJob,
                ..
            }
        ));
        let fx = sim.tick(MON + 6 * H + 30 * M);
        assert_eq!(fx[0], Effect::StopJob(JobAction::Record, MASTER.into()));
        assert!(matches!(&fx[1], Effect::StartJob(j) if j.id == 1));
        assert!(
            !fx.contains(&Effect::StopSource),
            "back to back: the source stays on"
        );
        assert!(sim.s.owns_source());
    }

    #[test]
    fn once_job_switches_itself_off_after_its_occurrence() {
        let mut j = job(1, 600, 630);
        j.repeat = Repeat::Once;
        let mut sim = Sim::new(vec![j], true);
        sim.tick(MON + 6 * H);
        assert!(!sim.s.take_dirty());
        sim.tick(MON + 6 * H + 30 * M);
        assert!(!sim.s.jobs[0].enabled);
        assert!(sim.s.take_dirty(), "to be saved");
        assert!(sim.tick(MON + 30 * H).is_empty(), "not again tomorrow");
    }

    #[test]
    fn disabling_or_deleting_a_running_job_stops_it() {
        let mut sim = Sim::new(vec![job(1, 600, 700)], true);
        sim.tick(MON + 6 * H);
        sim.s.jobs[0].enabled = false;
        let fx = sim.tick(MON + 6 * H + M);
        assert_eq!(
            fx,
            vec![
                Effect::StopJob(JobAction::Record, MASTER.into()),
                Effect::StopSource
            ]
        );
        let mut sim = Sim::new(vec![job(1, 600, 700)], true);
        sim.tick(MON + 6 * H);
        sim.s.jobs.clear();
        assert_eq!(
            sim.tick(MON + 6 * H + M)[0],
            Effect::StopJob(JobAction::Record, MASTER.into())
        );
    }

    #[test]
    fn nothing_fires_while_the_clock_is_not_set() {
        let mut sim = Sim::new(vec![job(1, 0, 0)], true);
        assert!(sim.tick(1_000).is_empty(), "1970: Pi before NTP sync");
        assert_eq!(sim.state(0, 1_000), JobState::ClockNotSet);
    }

    #[test]
    fn idle_job_reports_its_next_start_and_next_start_spans_jobs() {
        let s = Scheduler::new(vec![job(1, 900, 930), job(2, 700, 730)], true);
        let now = MON + 6 * H;
        let inp = Inputs::one(now, false, false);
        assert_eq!(
            s.job_state(0, &inp),
            JobState::Idle {
                next: Some(MON + 9 * H)
            }
        );
        assert_eq!(s.next_start(now), Some((1, MON + 7 * H)));
        assert!(!s.conflicts(0));
    }

    #[test]
    fn switched_off_scheduler_fires_nothing() {
        let mut sim = Sim::new(vec![job(1, 600, 630)], true);
        sim.s.enabled = false;
        assert!(sim.tick(MON + 6 * H).is_empty());
        assert_eq!(sim.state(0, MON + 6 * H), JobState::SchedulerOff);
        sim.s.enabled = true;
        assert!(
            sim.tick(MON + 6 * H + M)
                .iter()
                .any(|e| matches!(e, Effect::StartJob(_))),
            "switched back on inside the window: it starts"
        );
    }

    #[test]
    fn switching_off_mid_job_stops_it_and_leaves_the_source_to_the_user() {
        let mut sim = Sim::new(vec![job(1, 600, 700)], true);
        sim.tick(MON + 6 * H);
        assert!(sim.s.owns_source());
        sim.s.enabled = false;
        assert_eq!(
            sim.tick(MON + 6 * H + M),
            vec![Effect::StopJob(JobAction::Record, MASTER.into())]
        );
        assert!(sim.running, "the user is listening: the source stays on");
        assert!(!sim.s.owns_source());
        sim.s.enabled = true;
        assert!(
            sim.tick(MON + 6 * H + 2 * M).is_empty(),
            "the interrupted occurrence is skipped"
        );
    }

    fn tune(id: u64, start: u16) -> Job {
        Job {
            action: JobAction::Tune,
            // Older files may hold any end: it is ignored.
            ..job(id, start, start + 30)
        }
    }

    #[test]
    fn a_tune_job_tunes_once_at_its_start_and_holds_nothing() {
        let mut sim = Sim::new(vec![tune(1, 600)], true);
        assert!(sim.tick(MON + 6 * H - 1).is_empty());
        let fx = sim.tick(MON + 6 * H + 5);
        assert_eq!(fx[0], Effect::StartSource);
        assert!(matches!(&fx[1], Effect::StartJob(j) if j.id == 1));
        assert_eq!(fx.len(), 2, "the source is left running for listening");
        assert!(!sim.recording);
        assert!(!sim.s.owns_source(), "the source is the user's");
        assert!(sim.s.current_job().is_none(), "holds no slot");
        assert!(sim.tick(MON + 6 * H + 30).is_empty(), "fires once");
        assert_eq!(
            sim.state(0, MON + 6 * H + 30),
            JobState::Idle {
                next: Some(MON + 30 * H)
            }
        );
        assert!(sim.tick(MON + 6 * H + 31 * M).is_empty(), "no end");
        assert!(sim.running);
        assert_eq!(sim.s.next_start(MON + 6 * H), Some((0, MON + 30 * H)));
    }

    fn turn_off(id: u64, start: u16) -> Job {
        Job {
            action: JobAction::Off,
            bookmark: BookmarkRef::default(),
            tuning: crate::schedule::job::Tuning::default(),
            ..job(id, start, start + 30)
        }
    }

    #[test]
    fn a_turn_off_job_fires_once_and_holds_nothing() {
        let mut sim = Sim::new(vec![turn_off(1, 800)], true);
        assert!(sim.s.jobs[0].can_fire(), "it needs no bookmark");
        let fx = sim.tick(MON + 8 * H + 5);
        assert_eq!(fx, vec![Effect::TurnOff(sim.s.jobs[0].clone())]);
        assert!(!sim.running, "never starts the source");
        assert!(sim.s.current_job().is_none(), "holds no slot");
        assert!(sim.tick(MON + 8 * H + 30).is_empty(), "fires once");
        assert_eq!(
            sim.state(0, MON + 8 * H + 30),
            JobState::Idle {
                next: Some(MON + 32 * H)
            }
        );
    }

    #[test]
    fn a_turn_off_job_leaves_a_recording_vfo_on() {
        // the user records by hand
        let mut sim = Sim::new(vec![turn_off(1, 800)], true);
        sim.running = true;
        sim.recording = true;
        assert!(sim.tick(MON + 8 * H).is_empty());
        // a Record job runs over its minute
        let mut sim = Sim::new(vec![job(2, 750, 830), turn_off(1, 800)], true);
        sim.tick(MON + 7 * H + 50 * M);
        assert!(sim.recording);
        let fx = sim.tick(MON + 8 * H);
        assert!(!fx.iter().any(|e| matches!(e, Effect::TurnOff(_))));
    }

    #[test]
    fn the_last_of_a_tune_and_a_turn_off_in_one_minute_wins() {
        let mut sim = Sim::new(vec![tune(1, 800), turn_off(2, 800)], false);
        let fx = sim.tick(MON + 8 * H);
        assert!(matches!(&fx[..], [Effect::TurnOff(j)] if j.id == 2));
        let mut sim = Sim::new(vec![turn_off(2, 800), tune(1, 800)], false);
        let fx = sim.tick(MON + 8 * H);
        assert!(matches!(&fx[..], [Effect::StartJob(j)] if j.id == 1));
    }

    #[test]
    fn a_turn_off_job_is_neither_resumed_nor_a_previous_tune() {
        let mut s = Scheduler::new(vec![tune(1, 600), turn_off(2, 800)], true);
        assert!(
            s.resume(MON + 9 * H).is_empty(),
            "turned off last: no retune"
        );
        let r = s.resume(MON + 7 * H);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].job.id, 1, "tuned last");
        let mut rec = job(3, 900, 930);
        rec.after = After::PrevTune;
        assert_eq!(s.then_target(&rec, MON + 9 * H).map(|j| j.id), Some(1));
    }

    #[test]
    fn a_tune_job_without_auto_source_only_tunes() {
        let mut sim = Sim::new(vec![tune(1, 600)], false);
        let fx = sim.tick(MON + 6 * H);
        assert!(matches!(&fx[..], [Effect::StartJob(_)]));
        assert!(!sim.running);
    }

    #[test]
    fn a_tune_job_missed_in_its_minute_does_not_fire_later() {
        let mut sim = Sim::new(vec![tune(1, 600)], true);
        assert!(sim.tick(MON + 6 * H + M).is_empty());
    }

    #[test]
    fn a_record_job_can_start_in_the_tune_jobs_minute() {
        let mut sim = Sim::new(vec![job(2, 600, 630), tune(1, 600)], true);
        let fx = sim.tick(MON + 6 * H);
        assert_eq!(
            sim.started,
            vec![1, 2],
            "the tune first, then the recording"
        );
        assert_eq!(fx[0], Effect::StartSource);
        assert_eq!(fx.iter().filter(|e| **e == Effect::StartSource).count(), 1);
        assert!(sim.recording);
        assert!(!sim.s.conflicts(0) && !sim.s.conflicts(1), "no overlap");
        let fx = sim.tick(MON + 6 * H + 30 * M);
        assert_eq!(
            fx,
            vec![Effect::StopJob(JobAction::Record, MASTER.into())],
            "the tuned-in source stays"
        );
    }

    #[test]
    fn a_tune_job_spares_a_running_recording() {
        let mut sim = Sim::new(vec![job(2, 550, 630), tune(1, 600)], true);
        sim.tick(MON + 5 * H + 50 * M);
        sim.tick(MON + 6 * H);
        assert_eq!(sim.started, vec![2], "a running job is not retuned");
        let mut sim = Sim::new(vec![tune(1, 600)], true);
        sim.running = true;
        sim.recording = true;
        assert!(sim.tick(MON + 6 * H).is_empty(), "nor a manual recording");
    }

    #[test]
    fn a_once_tune_job_switches_itself_off_after_firing() {
        let mut sim = Sim::new(
            vec![Job {
                repeat: Repeat::Once,
                ..tune(1, 600)
            }],
            true,
        );
        sim.tick(MON + 6 * H);
        assert!(!sim.s.jobs[0].enabled);
        assert!(sim.s.take_dirty());
    }

    #[test]
    fn next_id_is_unused() {
        assert_eq!(Scheduler::default().next_id(), 1);
        let s = Scheduler::new(vec![job(4, 0, 0), job(2, 0, 0)], true);
        assert_eq!(s.next_id(), 5);
    }

    #[test]
    fn switching_on_restarts_an_open_recording_even_one_the_user_stopped() {
        let mut sim = Sim::new(vec![job(1, 600, 700)], true);
        sim.tick(MON + 6 * H);
        assert_eq!(sim.started, [1]);
        // Off: the recording stops, its occurrence is skipped.
        sim.s.enabled = false;
        sim.tick(MON + 6 * H + 10 * M);
        assert!(!sim.recording);
        sim.s.enabled = true;
        sim.tick(MON + 6 * H + 11 * M);
        assert_eq!(sim.started, [1], "without resume it stays skipped");
        assert_eq!(
            sim.s.resume(MON + 6 * H + 12 * M).pop(),
            None,
            "no Tune job to apply"
        );
        sim.tick(MON + 6 * H + 12 * M);
        assert_eq!(sim.started, [1, 1], "resumed in a new file");
        // A recording the user stopped is restarted too.
        sim.recording = false;
        sim.tick(MON + 6 * H + 13 * M);
        sim.s.resume(MON + 6 * H + 14 * M).pop();
        sim.tick(MON + 6 * H + 14 * M);
        assert_eq!(sim.started, [1, 1, 1]);
    }

    #[test]
    fn switching_on_applies_the_tune_job_that_fired_last() {
        let mut s = Scheduler::new(vec![tune(1, 600), tune(2, 1600), tune(3, 2300)], true);
        // 17:00: DSC 2 at 16:00 is the current one.
        let r = s.resume(MON + 17 * H).pop().unwrap();
        assert_eq!((r.job.id, r.at, r.after), (2, MON + 16 * H, None));
        // 02:00 on Monday: Sunday's 23:00.
        let r = s.resume(MON + 2 * H).pop().unwrap();
        assert_eq!((r.job.id, r.at), (3, MON - H));
        // An open Record job wins: it is what runs now.
        let mut s = Scheduler::new(vec![tune(1, 600), job(2, 1630, 1730)], true);
        assert_eq!(s.resume(MON + 17 * H).pop(), None);
        // Switched off: nothing.
        s.enabled = false;
        assert_eq!(s.resume(MON + 7 * H).pop(), None);
    }

    fn then(mut j: Job, after: After) -> Job {
        j.after = after;
        j
    }

    #[test]
    fn a_record_job_leaves_the_radio_on_the_previous_tune_job() {
        // DSC at 06:00 and 08:00; a fax 07:00-07:30 then back to DSC.
        let mut sim = Sim::new(
            vec![
                tune(1, 600),
                then(job(2, 700, 730), After::PrevTune),
                tune(3, 800),
            ],
            true,
        );
        sim.tick(MON + 6 * H);
        sim.tick(MON + 7 * H);
        let fx = sim.tick(MON + 7 * H + 30 * M);
        assert_eq!(sim.started, [1, 2, 1], "back to the 06:00 tune");
        assert!(
            matches!(&fx[..], [Effect::StopJob(_, _), Effect::Then(j, n)] if j.id == 1 && n == "job2")
        );
        assert!(sim.running, "the source stays on for the user");
        assert!(!sim.s.owns_source());
        // Before 06:00 the previous tune is Sunday's (every day).
        assert_eq!(
            sim.s
                .then_target(&sim.s.jobs[1].clone(), MON + 5 * H)
                .map(|j| j.id),
            Some(3)
        );
    }

    #[test]
    fn then_a_chosen_job_and_not_when_stopped_or_followed() {
        let mut sim = Sim::new(
            vec![
                then(job(1, 600, 630), After::Job(3)),
                job(2, 630, 700),
                tune(3, 900),
            ],
            true,
        );
        sim.tick(MON + 6 * H);
        sim.tick(MON + 6 * H + 30 * M);
        assert_eq!(sim.started, [1, 2], "the next recording wins");
        sim.tick(MON + 7 * H);
        assert_eq!(sim.started, [1, 2]);
        assert!(!sim.running, "job 2 has no Then: its source is stopped");
        // The next day: no job 2; job 1 ends into job 3's tuning.
        sim.s.jobs.remove(1);
        sim.tick(MON + 30 * H);
        sim.tick(MON + 30 * H + 30 * M);
        assert_eq!(sim.started, [1, 2, 1, 3]);
        // Stopped by the user: no Then.
        sim.tick(MON + 54 * H);
        sim.recording = false;
        sim.tick(MON + 54 * H + M);
        sim.tick(MON + 54 * H + 30 * M);
        assert_eq!(sim.started, [1, 2, 1, 3, 1]);
        // A gone target, or itself: nothing.
        let j = then(job(1, 600, 630), After::Job(1));
        assert_eq!(sim.s.then_target(&j, MON), None);
        let j = then(job(1, 600, 630), After::Job(99));
        assert_eq!(sim.s.then_target(&j, MON), None);
        // A Tune job has no end, so no Then.
        let mut t = tune(4, 600);
        t.after = After::PrevTune;
        assert_eq!(t.after(), After::None);
    }

    #[test]
    fn switching_on_restores_a_then_set_later_than_the_last_tune() {
        let mut s = Scheduler::new(
            vec![
                tune(1, 600),
                then(job(2, 700, 730), After::Job(3)),
                tune(3, 2000),
            ],
            true,
        );
        let r = s.resume(MON + 9 * H).pop().unwrap();
        assert_eq!((r.job.id, r.at), (3, MON + 7 * H + 30 * M));
        assert_eq!(r.after.as_deref(), Some("job2"));
        // A Tune job at the same second wins.
        s.jobs.push(tune(4, 730));
        let r = s.resume(MON + 9 * H).pop().unwrap();
        assert_eq!((r.job.id, r.after), (4, None));
    }

    #[test]
    fn a_job_with_its_own_vfo_is_a_lane_of_its_own_and_waits_for_a_free_vfo() {
        let mut a = job(1, 600, 630);
        a.vfo = crate::schedule::job::OWN.into();
        let mut b = job(2, 600, 630);
        b.vfo = crate::schedule::job::OWN.into();
        let mut s = Scheduler::new(vec![a, b], true);
        let now = MON + 6 * H;
        let mut inp = inputs(now, true, &[]);
        inp.free = 1;
        let fx = s.tick_with(&inp, &|_, _| None);
        assert_eq!(started(&fx), [(1, "(own)".to_string())], "one free VFO");
        assert_eq!(
            s.job_state(1, &inp),
            JobState::Waiting {
                why: Wait::NoFreeVfo,
                until: now + 30 * M
            }
        );
        assert!(!s.conflicts(0), "two own VFOs never overlap");
        // The first job's VFO records under its lane; the second gets one.
        let mut inp = inputs(now + M, true, &["(own) 1"]);
        inp.free = 1;
        let fx = s.tick_with(&inp, &|_, _| None);
        assert_eq!(started(&fx), [(2, "(own)".to_string())]);
        assert_eq!(s.current_on("(own) 2"), Some(2));
        // The user removes job 1's VFO: its run is skipped.
        assert!(s.stop_job(1));
        let mut inp = inputs(now + 2 * M, true, &["(own) 2"]);
        inp.free = 1;
        assert!(started(&s.tick_with(&inp, &|_, _| None)).is_empty());
        assert!(matches!(s.job_state(0, &inp), JobState::Skipped { .. }));
        // The window ends: job 2 stops on its lane, with no Then.
        let inp = inputs(now + 30 * M, true, &["(own) 2"]);
        let fx = s.tick_with(&inp, &|_, _| None);
        assert!(fx.contains(&Effect::StopJob(JobAction::Record, "(own) 2".into())));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Then(..))));
    }

    // ── Groups (0.6.5-b, spec 64) ────────────────────────────────────────

    fn group(id: u64, start: u16, end: Option<u16>) -> Group {
        Group {
            id,
            name: format!("g{id}"),
            window: match end {
                Some(e) => Window::new(start, e, [true; 7]),
                None => Window::new(start, start, [true; 7]).first_minute(),
            },
            has_end: end.is_some(),
            ..Group::default()
        }
    }

    fn member(mut j: Job, g: &Group) -> Job {
        g.mirror(&mut j);
        j
    }

    fn with_groups(jobs: Vec<Job>, groups: Vec<Group>) -> Scheduler {
        let mut s = Scheduler::new(jobs, true);
        s.groups = groups;
        s
    }

    #[test]
    fn a_groups_jobs_start_together_in_its_order_across_vfos() {
        // An earlier job on B would put B's lane first; the group's order
        // (Master first: it sets the center) wins at the group's start.
        let g = group(10, 600, Some(700));
        let tune_b = Job {
            action: JobAction::Tune,
            ..on(job(1, 300, 301), "B")
        };
        let mut s = with_groups(
            vec![
                tune_b,
                member(job(2, 0, 0), &g),
                member(on(job(3, 0, 0), "B"), &g),
            ],
            vec![g],
        );
        let fx = s.tick_with(&inputs(MON + 6 * H, true, &[]), &|_, _| None);
        assert_eq!(
            started(&fx),
            vec![(2, "Master".to_string()), (3, "B".to_string())]
        );
        // Swapped in the list: B first.
        let g = group(10, 600, Some(700));
        let mut s = with_groups(
            vec![member(on(job(3, 0, 0), "B"), &g), member(job(2, 0, 0), &g)],
            vec![g],
        );
        let fx = s.tick_with(&inputs(MON + 6 * H, true, &[]), &|_, _| None);
        assert_eq!(
            started(&fx),
            vec![(3, "B".to_string()), (2, "Master".to_string())]
        );
    }

    #[test]
    fn a_switched_off_group_fires_none_of_its_jobs() {
        let mut g = group(10, 600, Some(700));
        g.enabled = false;
        let mut sim = Sim::new(vec![member(job(1, 0, 0), &g)], true);
        sim.s.groups = vec![g];
        assert!(sim.tick(MON + 6 * H).is_empty());
        assert_eq!(sim.state(0, MON + 6 * H), JobState::Off);
        assert_eq!(sim.s.next_start(MON), None);
        sim.s.groups[0].enabled = true;
        assert!(
            !sim.tick(MON + 6 * H + M).is_empty(),
            "on again: it records"
        );
    }

    #[test]
    fn a_once_group_switches_itself_off_when_it_is_over_not_its_jobs() {
        let mut g = group(10, 600, Some(630));
        g.repeat = Repeat::Once;
        let tune = Job {
            action: JobAction::Tune,
            ..job(2, 0, 0)
        };
        let mut sim = Sim::new(
            vec![member(tune, &g), member(on(job(1, 0, 0), "B"), &g)],
            true,
        );
        sim.s.groups = vec![g];
        sim.tick(MON + 6 * H);
        assert!(sim.s.groups[0].enabled, "the tune fired: the group goes on");
        assert!(sim.s.jobs.iter().all(|j| j.enabled));
        sim.tick(MON + 6 * H + 30 * M);
        assert!(!sim.s.groups[0].enabled, "its occurrence is over");
        assert!(sim.s.jobs.iter().all(|j| j.enabled), "the jobs keep theirs");
        assert!(sim.s.take_dirty());
    }

    #[test]
    fn the_groups_then_runs_once_for_its_record_jobs_and_spares_recording_vfos() {
        // A watch group of two Tune jobs (Master, B); a group of two
        // recordings 0700-0730 whose Then is the watch group.
        let watch = group(10, 600, None);
        let mut rec = group(20, 700, Some(730));
        rec.after = After::Job(10);
        let tune = |id, vfo: &str| Job {
            action: JobAction::Tune,
            ..on(job(id, 0, 0), vfo)
        };
        let jobs = vec![
            member(tune(1, "Master"), &watch),
            member(tune(2, "B"), &watch),
            member(job(3, 0, 0), &rec),
            member(on(job(4, 0, 0), "B"), &rec),
        ];
        let mut s = with_groups(jobs, vec![watch, rec]);
        let none = |_: &Job, _: &[Held]| None;
        s.tick_with(&inputs(MON + 6 * H, true, &[]), &none);
        let thens = |fx: &[Effect]| -> Vec<u64> {
            fx.iter()
                .filter_map(|e| match e {
                    Effect::Then(j, _) => Some(j.id),
                    _ => None,
                })
                .collect()
        };
        let fx = s.tick_with(&inputs(MON + 7 * H, true, &[]), &none);
        assert_eq!(started(&fx).len(), 2);
        let fx = s.tick_with(&inputs(MON + 7 * H + 30 * M, true, &["Master", "B"]), &none);
        assert_eq!(
            thens(&fx),
            [1, 2],
            "the watch group again, each job once, in order"
        );
        // The next day the user records on B by hand: only Master's job
        // ran, and B is not retuned when it ends.
        s.tick_with(&inputs(MON + 30 * H, true, &[]), &none);
        s.tick_with(&inputs(MON + 31 * H, true, &["B"]), &none);
        let fx = s.tick_with(
            &inputs(MON + 31 * H + 30 * M, true, &["Master", "B"]),
            &none,
        );
        assert_eq!(thens(&fx), [1], "B records: left alone");
    }

    #[test]
    fn previous_tune_in_a_group_applies_the_whole_group() {
        let watch = group(10, 600, None);
        let tune = |id, vfo: &str| Job {
            action: JobAction::Tune,
            ..on(job(id, 0, 0), vfo)
        };
        let fax = then(job(5, 700, 730), After::PrevTune);
        let s = with_groups(
            vec![
                member(tune(1, "Master"), &watch),
                member(tune(2, "B"), &watch),
                fax.clone(),
            ],
            vec![watch],
        );
        let ids: Vec<u64> = s
            .then_targets(&fax, MON + 7 * H)
            .iter()
            .map(|j| j.id)
            .collect();
        assert_eq!(ids, [1, 2]);
        assert_eq!(s.then_target(&fax, MON + 7 * H).map(|j| j.id), Some(1));
        assert!(s.next_id() > 10, "ids are shared with the groups");
    }
}
