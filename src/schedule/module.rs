//! Schedule module state: the scheduler plus the left-panel view (pure).
//!
//! Panel field order (0.3.0, spec 19.5: one row each, then the job rows):
//! `[Manager]`, the scheduler's master [On]/[Off] switch, the jobs. ENTER on
//! a job opens the Manager page on it. The page has its own cursor
//! (`PageField`): the settings row (master switch, Auto start/stop, Local
//! time) and the job table; its function keys add, edit, copy, switch and
//! remove jobs. Jobs are kept ordered by their start time as shown (local
//! time when that is on), then end time, then the order they were added; the
//! selection follows its job when the order changes. Dialogs (the editor, the confirmation) are returned as a
//! `Request` for `AppState`, as in the Bookmarks module.
//!
//! Groups (0.6.5-b, spec 64): the rows are the list's blocks in order
//! ([`SchedRow`]): a job alone, or a group row followed by its jobs unless
//! it is folded. The cursor is a row; a group's jobs keep the group's
//! order, which `Alt+↑` / `Alt+↓` change.

use super::group::{Block, Group};
use super::job::Job;
use super::planner::Scheduler;
use super::store::{DEFAULT_LIST, ScheduleDoc, ScheduleList};

/// Job rows shown at once (the list scrolls).
pub const JOB_ROWS: usize = 6;

/// The panel's fields, in navigation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedField {
    /// `[Manager]`: open the module's page (spec 19.2).
    Manager,
    /// The master switch.
    Enabled,
    /// The list shown (`List:`).
    List,
    Items,
}

impl SchedField {
    pub const ALL: [SchedField; 4] = [
        SchedField::Manager,
        SchedField::Enabled,
        SchedField::List,
        SchedField::Items,
    ];

    fn step(self, dir: i32) -> Self {
        let n = Self::ALL.len() as i32;
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as i32;
        Self::ALL[(i + dir).rem_euclid(n) as usize]
    }
}

/// The Manager page's fields (spec 19.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageField {
    /// The settings row; `SchedSetting` says which one.
    Settings,
    /// The list rows (the cursor is the list shown).
    Lists,
    ListButtons,
    /// The job table.
    Table,
}

impl PageField {
    pub const ALL: [PageField; 4] = [
        PageField::Settings,
        PageField::Lists,
        PageField::ListButtons,
        PageField::Table,
    ];

    fn step(self, dir: i32) -> Self {
        let n = Self::ALL.len() as i32;
        let i = Self::ALL.iter().position(|f| *f == self).unwrap_or(0) as i32;
        Self::ALL[(i + dir).rem_euclid(n) as usize]
    }
}

/// The switches on the page's settings row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedSetting {
    Enabled,
    AutoSource,
    LocalTime,
}

impl SchedSetting {
    pub const ALL: [SchedSetting; 3] = [
        SchedSetting::Enabled,
        SchedSetting::AutoSource,
        SchedSetting::LocalTime,
    ];
}

/// An action that needs a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedRequest {
    None,
    /// Open the module's page in the Work Area.
    OpenPage,
    Add,
    Edit(usize),
    /// A new job from job `idx` (the editor opens on the copy).
    Copy(usize),
    Remove(usize),
    /// Pick a list to move job `idx` of the list shown to.
    Move(usize),
    /// Pick the list to show (panel `List:`).
    PickList,
    /// Ask for a new list's name / the shown list's new name.
    NewList,
    RenameList,
    /// Confirm deleting the list shown.
    DeleteList,
    /// Make the list shown the active one (asks while a job records).
    Activate,
    /// A new group (its editor, spec 64).
    AddGroup,
    /// Edit group `id`.
    EditGroup(u64),
    /// A new job in group `id` (F2 on a group row).
    AddTo(u64),
    /// Ask Ungroup / Delete with its jobs for group `id`.
    RemoveGroup(u64),
    /// Pick a list to move group `id` (with its jobs) to.
    MoveGroup(u64),
}

/// The page's list buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedListButton {
    New,
    Rename,
    Delete,
    Activate,
}

impl SchedListButton {
    pub const ALL: [SchedListButton; 4] = [
        SchedListButton::New,
        SchedListButton::Rename,
        SchedListButton::Delete,
        SchedListButton::Activate,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SchedListButton::New => "[New]",
            SchedListButton::Rename => "[Rename]",
            SchedListButton::Delete => "[Delete]",
            SchedListButton::Activate => "[Activate]",
        }
    }
}

/// A row of the job table and the panel's job rows (spec 64).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedRow {
    /// A group (by id).
    Group(u64),
    /// Job `idx` of the list shown; `true` when it is in a group (drawn
    /// indented under it).
    Job(usize, bool),
}

/// What is selected, by identity (kept across re-sorting).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sel {
    Job(u64),
    Group(u64),
}

/// The Schedule module.
#[derive(Debug, Clone, PartialEq)]
pub struct ScheduleModule {
    /// The planner, holding the active list's jobs and groups (only they
    /// run).
    pub scheduler: Scheduler,
    /// The lists in order; the active one's `jobs` and `groups` are kept in
    /// the scheduler (this entry's are empty meanwhile).
    lists: Vec<ScheduleList>,
    /// The list that runs.
    active: usize,
    /// The list shown and edited (panel and page); the cursor is in it.
    view: usize,
    /// Show and enter times in local time.
    pub local_time: bool,
    field: SchedField,
    page_field: PageField,
    setting: SchedSetting,
    list_button: SchedListButton,
    /// The selected row of [`Self::rows`].
    cursor: Option<usize>,
    /// First row shown.
    scroll: usize,
    /// Settings or jobs changed by the user (to be saved).
    dirty: bool,
    /// Local time's offset from UTC in minutes (orders the jobs when local
    /// time is shown).
    utc_offset_min: i32,
    /// The scheduler was switched on or a list activated: the current job
    /// is to be restored (taken by the app at its next tick).
    resume: bool,
}

impl Default for ScheduleModule {
    fn default() -> Self {
        Self::from_doc(ScheduleDoc::default())
    }
}

impl ScheduleModule {
    pub fn from_doc(doc: ScheduleDoc) -> Self {
        let mut lists = doc.lists;
        if lists.is_empty() {
            lists.push(ScheduleList {
                name: DEFAULT_LIST.to_string(),
                ..ScheduleList::default()
            });
        }
        // The jobs follow their groups (the file may have been edited).
        for l in &mut lists {
            super::group::normalize(&mut l.jobs, &l.groups);
        }
        let active = lists.iter().position(|l| l.name == doc.active).unwrap_or(0);
        let jobs = std::mem::take(&mut lists[active].jobs);
        let mut scheduler = Scheduler::new(jobs, doc.auto_source);
        scheduler.groups = std::mem::take(&mut lists[active].groups);
        scheduler.enabled = doc.enabled;
        let mut m = Self {
            scheduler,
            lists,
            active,
            view: active,
            local_time: doc.local_time,
            field: SchedField::Enabled,
            page_field: PageField::Table,
            setting: SchedSetting::Enabled,
            list_button: SchedListButton::New,
            cursor: None,
            scroll: 0,
            dirty: false,
            utc_offset_min: 0,
            resume: false,
        };
        m.sort_all();
        m.cursor = (!m.rows().is_empty()).then_some(0);
        m.clamp();
        m
    }

    // ── Lists (0.3.0, spec 19.8) ─────────────────────────────────────────

    pub fn list_names(&self) -> Vec<String> {
        self.lists.iter().map(|l| l.name.clone()).collect()
    }

    pub fn active_list(&self) -> usize {
        self.active
    }

    pub fn view_list(&self) -> usize {
        self.view
    }

    pub fn view_name(&self) -> &str {
        &self.lists[self.view].name
    }

    pub fn active_name(&self) -> &str {
        &self.lists[self.active].name
    }

    /// Whether the list shown is the one that runs (job states and the
    /// planner's indices apply only then).
    pub fn viewing_active(&self) -> bool {
        self.view == self.active
    }

    /// The number of jobs in list `i`.
    pub fn list_len(&self, i: usize) -> usize {
        if i == self.active {
            self.scheduler.jobs.len()
        } else {
            self.lists.get(i).map_or(0, |l| l.jobs.len())
        }
    }

    /// Show list `i` (the selection goes to its first row).
    pub fn select_list(&mut self, i: usize) {
        if i < self.lists.len() && i != self.view {
            self.view = i;
            self.cursor = (!self.rows().is_empty()).then_some(0);
            self.scroll = 0;
            self.clamp();
        }
    }

    pub fn cycle_list(&mut self, dir: i32) {
        let n = self.lists.len() as i32;
        self.select_list((self.view as i32 + dir).rem_euclid(n) as usize);
    }

    /// Make the list shown the one that runs. A job of the old list that is
    /// recording ends (the planner no longer finds it).
    pub fn activate_view(&mut self) {
        if self.view == self.active {
            return;
        }
        self.lists[self.active].jobs = std::mem::take(&mut self.scheduler.jobs);
        self.lists[self.active].groups = std::mem::take(&mut self.scheduler.groups);
        self.scheduler.jobs = std::mem::take(&mut self.lists[self.view].jobs);
        self.scheduler.groups = std::mem::take(&mut self.lists[self.view].groups);
        self.active = self.view;
        self.dirty = true;
        self.resume = self.scheduler.enabled;
    }

    /// Whether the current job is to be restored (once).
    pub fn take_resume(&mut self) -> bool {
        std::mem::take(&mut self.resume)
    }

    fn clean_list_name(&self, name: &str, except: Option<usize>) -> Result<String, String> {
        let n = name.trim();
        if n.is_empty() {
            return Err("A list needs a name".to_string());
        }
        if self
            .lists
            .iter()
            .enumerate()
            .any(|(i, l)| l.name == n && Some(i) != except)
        {
            return Err(format!("\"{n}\" already exists"));
        }
        Ok(n.to_string())
    }

    /// A list name not yet used ("New List", "New List (1)"...).
    pub fn unique_list_name(&self, base: &str) -> String {
        crate::bookmarks::model::unique_name(base, |n| self.lists.iter().any(|l| l.name == n))
    }

    /// Add an empty list and show it.
    pub fn create_list(&mut self, name: &str) -> Result<(), String> {
        let name = self.clean_list_name(name, None)?;
        self.lists.push(ScheduleList {
            name,
            ..ScheduleList::default()
        });
        self.dirty = true;
        self.select_list(self.lists.len() - 1);
        Ok(())
    }

    pub fn rename_list(&mut self, name: &str) -> Result<(), String> {
        let name = self.clean_list_name(name, Some(self.view))?;
        self.lists[self.view].name = name;
        self.dirty = true;
        Ok(())
    }

    /// Delete the list shown; the active list cannot be deleted.
    pub fn delete_list(&mut self) -> Result<(), String> {
        if self.view == self.active {
            return Err("The active list cannot be deleted".to_string());
        }
        self.lists.remove(self.view);
        if self.active > self.view {
            self.active -= 1;
        }
        self.dirty = true;
        let v = self.view.min(self.lists.len() - 1);
        self.view = usize::MAX;
        self.select_list(v);
        Ok(())
    }

    /// The jobs and groups of list `i`.
    fn list_mut(&mut self, i: usize) -> (&mut Vec<Job>, &mut Vec<Group>) {
        if i == self.active {
            (&mut self.scheduler.jobs, &mut self.scheduler.groups)
        } else {
            let l = &mut self.lists[i];
            (&mut l.jobs, &mut l.groups)
        }
    }

    /// Move job `idx` of the list shown into list `target` (a fresh id; it
    /// stays selected in its new list). A job in a group leaves it first
    /// (with the group's times).
    pub fn move_job(&mut self, idx: usize, target: usize) {
        if target >= self.lists.len() || target == self.view || idx >= self.jobs().len() {
            return;
        }
        let mut job = self.jobs_mut().remove(idx);
        if let Some(g) = super::group::group_of(&job, self.groups()).cloned() {
            g.release(&mut job);
        }
        job.id = self.next_id();
        self.list_mut(target).0.push(job.clone());
        self.dirty = true;
        self.view = target;
        self.sort_jobs();
        self.select(Sel::Job(job.id));
    }

    /// Move group `id` of the list shown, with its jobs, into list `target`
    /// (fresh ids; it stays selected in its new list).
    pub fn move_group(&mut self, id: u64, target: usize) {
        if target >= self.lists.len() || target == self.view {
            return;
        }
        let Some(pos) = self.groups().iter().position(|g| g.id == id) else {
            return;
        };
        let mut group = self.groups_mut().remove(pos);
        let mut jobs: Vec<Job> = Vec::new();
        let list = self.jobs_mut();
        let mut i = 0;
        while i < list.len() {
            if list[i].group == Some(id) {
                jobs.push(list.remove(i));
            } else {
                i += 1;
            }
        }
        group.id = self.next_id();
        for (id, j) in (group.id + 1..).zip(jobs.iter_mut()) {
            j.id = id;
            group.mirror(j);
        }
        let gid = group.id;
        let (dj, dg) = self.list_mut(target);
        dg.push(group);
        dj.extend(jobs);
        self.dirty = true;
        self.view = target;
        self.sort_jobs();
        self.select(Sel::Group(gid));
    }

    /// An id not used by any job or group of any list.
    fn next_id(&self) -> u64 {
        self.lists
            .iter()
            .flat_map(|l| {
                l.jobs
                    .iter()
                    .map(|j| j.id)
                    .chain(l.groups.iter().map(|g| g.id))
            })
            .chain(self.scheduler.jobs.iter().map(|j| j.id))
            .chain(self.scheduler.groups.iter().map(|g| g.id))
            .max()
            .map_or(1, |m| m + 1)
    }

    fn jobs_mut(&mut self) -> &mut Vec<Job> {
        self.list_mut(self.view).0
    }

    fn groups_mut(&mut self) -> &mut Vec<Group> {
        self.list_mut(self.view).1
    }

    /// The groups of the list shown.
    pub fn groups(&self) -> &[Group] {
        if self.view == self.active {
            &self.scheduler.groups
        } else {
            &self.lists[self.view].groups
        }
    }

    /// Group `id` of the list shown.
    pub fn group(&self, id: u64) -> Option<&Group> {
        self.groups().iter().find(|g| g.id == id)
    }

    /// Whether job `job` of the list shown may fire (its group's switch
    /// too).
    pub fn fires(&self, job: &Job) -> bool {
        super::group::fires(job, self.groups())
    }

    /// The jobs of group `id` in the list shown, in its order (indices).
    pub fn members(&self, id: u64) -> Vec<usize> {
        self.jobs()
            .iter()
            .enumerate()
            .filter(|(_, j)| j.group == Some(id))
            .map(|(i, _)| i)
            .collect()
    }

    /// Set local time's offset from UTC (called every tick); re-sorts the
    /// jobs when it changed (DST) and local time is shown.
    pub fn set_utc_offset(&mut self, offset_min: i32) {
        if offset_min != self.utc_offset_min {
            self.utc_offset_min = offset_min;
            self.sort_all();
        }
    }

    /// Sort every list (the selection stays on its row in the list shown).
    fn sort_all(&mut self) {
        let offset = self.shown_offset();
        for i in 0..self.lists.len() {
            if i != self.view {
                let (jobs, groups) = self.list_mut(i);
                super::group::sort_jobs(jobs, groups, offset);
            }
        }
        self.sort_jobs();
    }

    /// The offset the job times are shown in (0 in UTC).
    fn shown_offset(&self) -> i32 {
        if self.local_time {
            self.utc_offset_min
        } else {
            0
        }
    }

    /// Order the jobs by their shown start, then end time (stable, so equal
    /// windows keep the order they were added in), a group's jobs together
    /// in their order. The selection stays on its row.
    fn sort_jobs(&mut self) {
        let offset = self.shown_offset();
        let selected = self.selection();
        let view = self.view;
        let (jobs, groups) = self.list_mut(view);
        super::group::sort_jobs(jobs, groups, offset);
        match selected {
            Some(s) => self.select(s),
            None => self.clamp(),
        }
    }

    /// A VFO was renamed: the jobs of every list follow (spec 37.7).
    pub fn rename_vfo(&mut self, old: &str, new: &str) {
        self.scheduler.rename_vfo(old, new);
        for l in &mut self.lists {
            for j in l.jobs.iter_mut().filter(|j| j.vfo == old) {
                j.vfo = new.to_string();
                self.dirty = true;
            }
        }
        if self.scheduler.take_dirty() {
            self.dirty = true;
        }
    }

    pub fn to_doc(&self) -> ScheduleDoc {
        let mut lists = self.lists.clone();
        lists[self.active].jobs = self.scheduler.jobs.clone();
        lists[self.active].groups = self.scheduler.groups.clone();
        ScheduleDoc {
            enabled: self.scheduler.enabled,
            auto_source: self.scheduler.auto_source,
            local_time: self.local_time,
            active: self.lists[self.active].name.clone(),
            lists,
            ..ScheduleDoc::default()
        }
    }

    /// The jobs of the list shown.
    pub fn jobs(&self) -> &[Job] {
        if self.view == self.active {
            &self.scheduler.jobs
        } else {
            &self.lists[self.view].jobs
        }
    }

    /// The rows of the list shown, in order: the jobs alone, the groups
    /// with their jobs under them (none while folded).
    pub fn rows(&self) -> Vec<SchedRow> {
        let mut out = Vec::new();
        for b in super::group::blocks(self.jobs(), self.groups(), self.shown_offset()) {
            match b {
                Block::Job(i) => out.push(SchedRow::Job(i, false)),
                Block::Group(id, v) => {
                    out.push(SchedRow::Group(id));
                    if !self.group(id).is_some_and(|g| g.folded) {
                        out.extend(v.into_iter().map(|i| SchedRow::Job(i, true)));
                    }
                }
            }
        }
        out
    }

    /// The selected row.
    pub fn selected_row(&self) -> Option<SchedRow> {
        self.cursor.and_then(|c| self.rows().get(c).copied())
    }

    /// The selected job's index (None on a group row).
    pub fn selected_index(&self) -> Option<usize> {
        match self.selected_row()? {
            SchedRow::Job(i, _) => Some(i),
            SchedRow::Group(_) => None,
        }
    }

    /// The selected group: its row, or the group of the selected job.
    pub fn selected_group(&self) -> Option<&Group> {
        match self.selected_row()? {
            SchedRow::Group(id) => self.group(id),
            SchedRow::Job(i, _) => super::group::group_of(self.jobs().get(i)?, self.groups()),
        }
    }

    fn selection(&self) -> Option<Sel> {
        match self.selected_row()? {
            SchedRow::Group(id) => Some(Sel::Group(id)),
            SchedRow::Job(i, _) => self.jobs().get(i).map(|j| Sel::Job(j.id)),
        }
    }

    /// Put the cursor on `s` (its group's row when its group is folded).
    fn select(&mut self, s: Sel) {
        let rows = self.rows();
        let jobs = self.jobs();
        let pos = |want: &dyn Fn(&SchedRow) -> bool| rows.iter().position(want);
        let found = match s {
            Sel::Group(id) => pos(&|r| *r == SchedRow::Group(id)),
            Sel::Job(id) => pos(&|r| matches!(r, SchedRow::Job(i, _) if jobs[*i].id == id))
                .or_else(|| {
                    let g = jobs.iter().find(|j| j.id == id)?.group?;
                    pos(&|r| *r == SchedRow::Group(g))
                }),
        };
        if let Some(c) = found {
            self.cursor = Some(c);
        }
        self.clamp();
    }

    /// Select job `idx` of the list shown (its group's row when folded).
    pub fn select_job(&mut self, idx: usize) {
        if let Some(j) = self.jobs().get(idx) {
            self.select(Sel::Job(j.id));
        }
    }

    /// Select group `id`.
    pub fn select_group(&mut self, id: u64) {
        self.select(Sel::Group(id));
    }

    pub fn field(&self) -> SchedField {
        self.field
    }

    pub fn page_field(&self) -> PageField {
        self.page_field
    }

    pub fn setting(&self) -> SchedSetting {
        self.setting
    }

    pub fn list_button(&self) -> SchedListButton {
        self.list_button
    }

    /// Press a list button on the page.
    pub fn press_list_button(&mut self, b: SchedListButton) -> SchedRequest {
        self.page_field = PageField::ListButtons;
        self.list_button = b;
        match b {
            SchedListButton::New => SchedRequest::NewList,
            SchedListButton::Rename => SchedRequest::RenameList,
            SchedListButton::Delete => SchedRequest::DeleteList,
            SchedListButton::Activate => SchedRequest::Activate,
        }
    }

    /// A click on the page's list row `i`.
    pub fn click_page_list(&mut self, i: usize) {
        self.page_field = PageField::Lists;
        self.select_list(i);
    }

    pub fn move_request(&self) -> SchedRequest {
        match self.selected_row() {
            Some(SchedRow::Group(id)) => SchedRequest::MoveGroup(id),
            Some(SchedRow::Job(i, _)) => SchedRequest::Move(i),
            None => SchedRequest::None,
        }
    }

    /// The selected row (an index into [`Self::rows`]).
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    pub fn scroll(&self) -> usize {
        self.scroll
    }

    pub fn selected_job(&self) -> Option<&Job> {
        self.selected_index().and_then(|i| self.jobs().get(i))
    }

    /// Whether anything needs saving (user edits or the scheduler switching
    /// a Once job off). Clears the flags.
    pub fn take_dirty(&mut self) -> bool {
        let sched = self.scheduler.take_dirty();
        std::mem::take(&mut self.dirty) || sched
    }

    fn clamp(&mut self) {
        let n = self.rows().len();
        self.cursor = match (n, self.cursor) {
            (0, _) => None,
            (_, None) => Some(0),
            (_, Some(c)) => Some(c.min(n - 1)),
        };
        if let Some(c) = self.cursor {
            if c < self.scroll {
                self.scroll = c;
            } else if c >= self.scroll + JOB_ROWS {
                self.scroll = c + 1 - JOB_ROWS;
            }
        }
        self.scroll = self.scroll.min(n.saturating_sub(JOB_ROWS));
    }

    // ── Navigation ───────────────────────────────────────────────────────

    pub fn select_field(&mut self, f: SchedField) {
        self.field = f;
    }

    /// Put the page's cursor on setting `s`.
    pub fn select_setting(&mut self, s: SchedSetting) {
        self.page_field = PageField::Settings;
        self.setting = s;
    }

    /// A click on the page's row `row` (an index into `rows()`).
    pub fn click_page_row(&mut self, row: usize) {
        if row < self.rows().len() {
            self.page_field = PageField::Table;
            self.cursor = Some(row);
            self.clamp();
        }
    }

    /// A click on panel row `pos` (index into the visible window).
    pub fn click_row(&mut self, pos: usize) {
        let i = self.scroll + pos;
        if i < self.rows().len() {
            self.field = SchedField::Items;
            self.cursor = Some(i);
            self.clamp();
        }
    }

    pub fn up(&mut self) {
        if self.field == SchedField::Items
            && let Some(c) = self.cursor
            && c > 0
        {
            self.cursor = Some(c - 1);
            self.clamp();
            return;
        }
        self.field = self.field.step(-1);
        if self.field == SchedField::Items {
            self.cursor = self.rows().len().checked_sub(1);
            self.clamp();
        }
    }

    pub fn down(&mut self) {
        if self.field == SchedField::Items
            && let Some(c) = self.cursor
            && c + 1 < self.rows().len()
        {
            self.cursor = Some(c + 1);
            self.clamp();
            return;
        }
        self.field = self.field.step(1);
        if self.field == SchedField::Items {
            self.cursor = (!self.rows().is_empty()).then_some(0);
            self.clamp();
        }
    }

    pub fn first(&mut self) {
        if self.field == SchedField::Items && !self.rows().is_empty() {
            self.cursor = Some(0);
            self.clamp();
        }
    }

    pub fn last(&mut self) {
        if self.field == SchedField::Items {
            self.cursor = self.rows().len().checked_sub(1);
            self.clamp();
        }
    }

    /// Scroll the job window (wheel) without moving the selection.
    pub fn scroll_view(&mut self, delta: i32) {
        let max = self.rows().len().saturating_sub(JOB_ROWS) as i32;
        self.scroll = (self.scroll as i32 + delta).clamp(0, max) as usize;
    }

    /// Left/Right: flip a checkbox, or move between buttons.
    pub fn horizontal(&mut self, dir: i32) {
        match self.field {
            SchedField::Enabled => {
                self.enter();
            }
            SchedField::List | SchedField::Items => self.cycle_list(dir),
            SchedField::Manager => {}
        }
    }

    /// ENTER on the focused panel field: `[Manager]` and a job open the
    /// page (on that job), the master switch flips, a group row folds or
    /// unfolds.
    pub fn enter(&mut self) -> SchedRequest {
        match self.field {
            SchedField::Manager => SchedRequest::OpenPage,
            SchedField::Enabled => {
                self.flip(SchedSetting::Enabled);
                SchedRequest::None
            }
            SchedField::List => SchedRequest::PickList,
            SchedField::Items => {
                if let Some(SchedRow::Group(id)) = self.selected_row() {
                    self.toggle_fold(id);
                    return SchedRequest::None;
                }
                self.page_field = PageField::Table;
                SchedRequest::OpenPage
            }
        }
    }

    /// Flip one of the switches.
    pub fn flip(&mut self, s: SchedSetting) {
        match s {
            SchedSetting::Enabled => {
                self.scheduler.enabled = !self.scheduler.enabled;
                self.resume = self.scheduler.enabled;
            }
            SchedSetting::AutoSource => self.scheduler.auto_source = !self.scheduler.auto_source,
            SchedSetting::LocalTime => {
                self.local_time = !self.local_time;
                self.sort_all();
            }
        }
        self.dirty = true;
    }

    // ── The Manager page (spec 19.5) ─────────────────────────────────────

    /// Up on the page: the previous row or list, else the previous field
    /// (wrapping; into the table at its last row).
    pub fn page_up(&mut self) {
        match (self.page_field, self.cursor) {
            (PageField::Table, Some(c)) if c > 0 => {
                self.cursor = Some(c - 1);
                return self.clamp();
            }
            (PageField::Lists, _) if self.view > 0 => return self.select_list(self.view - 1),
            _ => {}
        }
        self.page_field = self.page_field.step(-1);
        match self.page_field {
            PageField::Table => {
                self.cursor = self.rows().len().checked_sub(1);
                self.clamp();
            }
            PageField::Lists => self.select_list(self.lists.len() - 1),
            _ => {}
        }
    }

    /// Down on the page: the next row or list, else the next field
    /// (wrapping).
    pub fn page_down(&mut self) {
        match (self.page_field, self.cursor) {
            (PageField::Table, Some(c)) if c + 1 < self.rows().len() => {
                self.cursor = Some(c + 1);
                return self.clamp();
            }
            (PageField::Lists, _) if self.view + 1 < self.lists.len() => {
                return self.select_list(self.view + 1);
            }
            _ => {}
        }
        self.page_field = self.page_field.step(1);
        match self.page_field {
            PageField::Table => {
                self.cursor = (!self.rows().is_empty()).then_some(0);
                self.clamp();
            }
            PageField::Lists => self.select_list(0),
            _ => {}
        }
    }

    /// Left/Right on the settings row move between its switches.
    pub fn page_horizontal(&mut self, dir: i32) {
        match self.page_field {
            PageField::Settings => {
                let all = SchedSetting::ALL;
                let i = all.iter().position(|s| *s == self.setting).unwrap_or(0) as i32;
                self.setting = all[(i + dir).rem_euclid(all.len() as i32) as usize];
            }
            PageField::ListButtons => {
                let all = SchedListButton::ALL;
                let i = all.iter().position(|b| *b == self.list_button).unwrap_or(0) as i32;
                self.list_button = all[(i + dir).rem_euclid(all.len() as i32) as usize];
            }
            PageField::Lists | PageField::Table => self.cycle_list(dir),
        }
    }

    /// ENTER on the page: flip the switch, edit the job, fold or unfold
    /// the group.
    pub fn page_enter(&mut self) -> SchedRequest {
        match self.page_field {
            PageField::Settings => {
                self.flip(self.setting);
                SchedRequest::None
            }
            PageField::Lists => {
                self.page_field = PageField::Table;
                self.cursor = (!self.rows().is_empty()).then_some(0);
                self.clamp();
                SchedRequest::None
            }
            PageField::ListButtons => self.press_list_button(self.list_button),
            PageField::Table => {
                if let Some(SchedRow::Group(id)) = self.selected_row() {
                    self.toggle_fold(id);
                    return SchedRequest::None;
                }
                self.edit_request()
            }
        }
    }

    pub fn edit_request(&self) -> SchedRequest {
        match self.selected_row() {
            Some(SchedRow::Group(id)) => SchedRequest::EditGroup(id),
            Some(SchedRow::Job(i, _)) => SchedRequest::Edit(i),
            None => SchedRequest::None,
        }
    }

    /// F2: a new job; on a group row, a new job in that group.
    pub fn add_request(&self) -> SchedRequest {
        match self.selected_row() {
            Some(SchedRow::Group(id)) => SchedRequest::AddTo(id),
            _ => SchedRequest::Add,
        }
    }

    pub fn copy_request(&self) -> SchedRequest {
        self.selected_index()
            .map_or(SchedRequest::None, SchedRequest::Copy)
    }

    /// The page's Delete / F8.
    pub fn remove_request(&self) -> SchedRequest {
        match self.selected_row() {
            Some(SchedRow::Group(id)) => SchedRequest::RemoveGroup(id),
            Some(SchedRow::Job(i, _)) => SchedRequest::Remove(i),
            None => SchedRequest::None,
        }
    }

    /// Switch the selected job or group off or on (F5).
    pub fn toggle_job(&mut self) {
        match self.selected_row() {
            Some(SchedRow::Group(id)) => {
                if let Some(g) = self.groups_mut().iter_mut().find(|g| g.id == id) {
                    g.enabled = !g.enabled;
                    self.dirty = true;
                }
            }
            Some(SchedRow::Job(i, _)) => {
                let j = &mut self.jobs_mut()[i];
                j.enabled = !j.enabled;
                self.dirty = true;
            }
            None => {}
        }
    }

    /// Fold or unfold group `id` (saved).
    pub fn toggle_fold(&mut self, id: u64) {
        let sel = self.selection();
        if let Some(g) = self.groups_mut().iter_mut().find(|g| g.id == id) {
            g.folded = !g.folded;
            self.dirty = true;
        }
        if let Some(s) = sel {
            self.select(s);
        }
    }

    /// `Alt+↑` / `Alt+↓`: move the selected job of a group up / down in
    /// the group (the order its jobs start in). Whether it moved.
    pub fn move_in_group(&mut self, dir: i32) -> bool {
        let Some(i) = self.selected_index() else {
            return false;
        };
        let jobs = self.jobs();
        let Some(g) = jobs[i].group else {
            return false;
        };
        let members = self.members(g);
        let Some(p) = members.iter().position(|m| *m == i) else {
            return false;
        };
        let q = p as i32 + dir;
        if q < 0 || q as usize >= members.len() {
            return false;
        }
        let id = jobs[i].id;
        self.jobs_mut().swap(i, members[q as usize]);
        self.dirty = true;
        self.sort_jobs();
        self.select(Sel::Job(id));
        true
    }

    // ── Editing jobs ─────────────────────────────────────────────────────

    /// Add `job` (a fresh id is assigned) or replace job `original`, keeping
    /// its id. Selects it. A job in a group gets the group's times; one
    /// joining a group comes last in it.
    pub fn save_job(&mut self, original: Option<usize>, mut job: Job) {
        if let Some(g) = super::group::group_of(&job, self.groups()).cloned() {
            g.mirror(&mut job);
        } else {
            job.group = None;
        }
        match original.filter(|i| *i < self.jobs().len()) {
            Some(i) => {
                job.id = self.jobs()[i].id;
                if self.jobs()[i].group != job.group {
                    // into another group (or out of one): last in it
                    self.jobs_mut().remove(i);
                    self.jobs_mut().push(job.clone());
                } else {
                    self.jobs_mut()[i] = job.clone();
                }
            }
            None => {
                job.id = self.next_id();
                self.jobs_mut().push(job.clone());
            }
        }
        self.field = SchedField::Items;
        self.dirty = true;
        self.sort_jobs();
        self.select(Sel::Job(job.id));
    }

    pub fn remove_job(&mut self, idx: usize) {
        if idx < self.jobs().len() {
            self.jobs_mut().remove(idx);
            self.dirty = true;
            self.clamp();
        }
    }

    // ── Groups (spec 64) ─────────────────────────────────────────────────

    /// Whether `name` names a group of the list shown other than `except`.
    pub fn group_name_taken(&self, name: &str, except: Option<u64>) -> bool {
        self.groups()
            .iter()
            .any(|g| g.name == name.trim() && Some(g.id) != except)
    }

    /// Add `group` (a fresh id) or replace group `original`; its jobs become
    /// `members` (job ids, in this order): the others it had leave it
    /// (with its times). Selects it and returns its id.
    pub fn save_group(&mut self, original: Option<u64>, mut group: Group, members: &[u64]) -> u64 {
        let old = original.and_then(|id| self.group(id)).cloned();
        group.id = old.as_ref().map_or_else(|| self.next_id(), |g| g.id);
        let id = group.id;
        match self.groups_mut().iter_mut().find(|g| g.id == id) {
            Some(g) => *g = group.clone(),
            None => self.groups_mut().push(group.clone()),
        }
        let jobs = self.jobs_mut();
        // A job taken out keeps the times it had in the group.
        let from = old.as_ref().unwrap_or(&group);
        for j in jobs.iter_mut() {
            if j.group == Some(id) && !members.contains(&j.id) {
                from.release(j);
            }
        }
        // The members, in their order, after the other jobs.
        let mut taken: Vec<Job> = Vec::new();
        for m in members {
            if let Some(p) = jobs.iter().position(|j| j.id == *m) {
                let mut j = jobs.remove(p);
                group.mirror(&mut j);
                taken.push(j);
            }
        }
        jobs.extend(taken);
        self.dirty = true;
        self.sort_jobs();
        self.select(Sel::Group(id));
        id
    }

    /// Delete group `id`: its jobs too, or they stay with its times.
    pub fn remove_group(&mut self, id: u64, with_jobs: bool) {
        let Some(pos) = self.groups().iter().position(|g| g.id == id) else {
            return;
        };
        let g = self.groups_mut().remove(pos);
        let jobs = self.jobs_mut();
        if with_jobs {
            jobs.retain(|j| j.group != Some(id));
        } else {
            for j in jobs.iter_mut().filter(|j| j.group == Some(id)) {
                g.release(j);
            }
        }
        self.dirty = true;
        self.sort_jobs();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::job::BookmarkRef;

    fn job(name: &str) -> Job {
        Job {
            bookmark: BookmarkRef {
                list: "General".into(),
                name: name.into(),
            },
            ..Job::default()
        }
    }

    fn module_with(n: usize) -> ScheduleModule {
        let mut m = ScheduleModule::default();
        for i in 0..n {
            m.save_job(None, job(&format!("j{i}")));
        }
        m.take_dirty();
        m
    }

    #[test]
    fn fields_cycle_and_job_rows_scroll() {
        assert_eq!(
            ScheduleModule::default().field(),
            SchedField::Enabled,
            "master switch first"
        );
        let mut m = module_with(8);
        m.select_field(SchedField::Enabled);
        m.down();
        assert_eq!(m.field(), SchedField::List);
        m.down();
        assert_eq!((m.field(), m.cursor()), (SchedField::Items, Some(0)));
        for _ in 0..7 {
            m.down();
        }
        assert_eq!(m.cursor(), Some(7));
        assert_eq!(m.scroll(), 8 - JOB_ROWS, "the window follows");
        m.down();
        assert_eq!(m.field(), SchedField::Manager, "wraps");
        m.up();
        assert_eq!((m.field(), m.cursor()), (SchedField::Items, Some(7)));
    }

    #[test]
    fn checkboxes_flip_and_mark_dirty() {
        let mut m = module_with(0);
        assert!(m.scheduler.enabled, "on by default");
        m.enter();
        assert!(!m.scheduler.enabled, "[On]/[Off] flips the master switch");
        assert!(!m.to_doc().enabled, "and it is saved");
        assert!(m.take_dirty());
        m.select_setting(SchedSetting::AutoSource);
        assert!(m.scheduler.auto_source);
        m.page_enter();
        assert!(!m.scheduler.auto_source);
        assert!(m.take_dirty());
        m.page_horizontal(1);
        assert_eq!(m.setting(), SchedSetting::LocalTime);
        m.page_enter();
        assert!(m.local_time);
        assert!(m.to_doc().local_time);
    }

    #[test]
    fn page_keys_request_dialogs_and_toggle_switches_a_job() {
        let mut m = module_with(2);
        m.click_page_row(1);
        assert_eq!(m.page_field(), PageField::Table);
        assert_eq!(m.edit_request(), SchedRequest::Edit(1));
        assert_eq!(m.copy_request(), SchedRequest::Copy(1));
        assert_eq!(m.remove_request(), SchedRequest::Remove(1));
        assert_eq!(
            m.page_enter(),
            SchedRequest::Edit(1),
            "ENTER on a row edits"
        );
        m.toggle_job();
        assert!(!m.jobs()[1].enabled);
        assert!(m.take_dirty());
        // the panel: ENTER on a job opens the page on it
        m.select_field(SchedField::Items);
        assert_eq!(m.enter(), SchedRequest::OpenPage);
        m.select_field(SchedField::Manager);
        assert_eq!(m.enter(), SchedRequest::OpenPage);
    }

    #[test]
    fn the_page_walks_settings_and_jobs() {
        let mut m = module_with(3);
        m.click_page_row(0);
        m.page_up();
        assert_eq!(
            m.page_field(),
            PageField::ListButtons,
            "up from the first job"
        );
        m.page_up();
        assert_eq!(m.page_field(), PageField::Lists);
        m.page_up();
        assert_eq!(m.page_field(), PageField::Settings);
        m.page_up();
        assert_eq!(
            (m.page_field(), m.cursor()),
            (PageField::Table, Some(2)),
            "wraps"
        );
        m.page_down();
        assert_eq!(m.page_field(), PageField::Settings, "past the last job");
    }

    #[test]
    fn edit_keeps_the_id_and_add_assigns_a_new_one() {
        let mut m = module_with(2);
        let id1 = m.jobs()[1].id;
        m.save_job(Some(1), job("renamed"));
        assert_eq!(m.jobs()[1].id, id1);
        assert_eq!(m.jobs()[1].name(), "renamed");
        m.save_job(None, job("new"));
        assert_eq!(m.jobs().len(), 3);
        assert!(m.jobs()[2].id > id1);
        assert_eq!(m.cursor(), Some(2), "new job selected");
    }

    #[test]
    fn removing_keeps_a_valid_selection() {
        let mut m = module_with(2);
        m.click_row(1);
        m.remove_job(1);
        assert_eq!(m.cursor(), Some(0));
        m.remove_job(0);
        assert_eq!(m.cursor(), None);
        assert!(m.take_dirty());
    }

    fn timed(name: &str, start: u16, end: u16) -> Job {
        Job {
            window: crate::schedule::window::Window::new(start, end, [true; 7]),
            ..job(name)
        }
    }

    fn names(m: &ScheduleModule) -> Vec<String> {
        m.jobs().iter().map(|j| j.name().to_string()).collect()
    }

    #[test]
    fn jobs_are_ordered_by_start_time_and_the_selection_follows() {
        let mut m = ScheduleModule::default();
        m.save_job(None, timed("late", 1650, 1651));
        m.save_job(None, timed("early", 724, 745));
        assert_eq!(names(&m), ["early", "late"]);
        assert_eq!(
            m.selected_job().unwrap().name(),
            "early",
            "the new job stays selected"
        );
        m.save_job(None, timed("mid", 1500, 1501));
        assert_eq!(names(&m), ["early", "mid", "late"]);
        assert_eq!(m.cursor(), Some(1));
        // Editing the start moves the job; it stays selected.
        m.save_job(Some(0), timed("early", 1700, 1710));
        assert_eq!(names(&m), ["mid", "late", "early"]);
        assert_eq!(m.selected_job().unwrap().name(), "early");
        // Same start: by end, then the order they were added.
        m.save_job(None, timed("mid2", 1500, 1501));
        m.save_job(None, timed("mid0", 1500, 1502));
        assert_eq!(&names(&m)[..3], ["mid", "mid2", "mid0"]);
    }

    #[test]
    fn loading_sorts_and_local_time_orders_by_the_shown_time() {
        let doc = ScheduleDoc::with_jobs(vec![timed("b", 2300, 2330), timed("a", 100, 130)]);
        let mut m = ScheduleModule::from_doc(doc);
        assert_eq!(names(&m), ["a", "b"], "sorted on load");
        assert!(!m.take_dirty(), "sorting alone is not a change");
        // UTC+3: b shows 0200, a shows 0400.
        m.set_utc_offset(180);
        assert_eq!(names(&m), ["a", "b"], "UTC shown: offset ignored");
        m.flip(SchedSetting::LocalTime);
        assert_eq!(names(&m), ["b", "a"], "local time shown");
        m.set_utc_offset(0);
        assert_eq!(names(&m), ["a", "b"], "offset change (DST) re-sorts");
    }

    #[test]
    fn doc_round_trip() {
        let m = module_with(2);
        let back = ScheduleModule::from_doc(m.to_doc());
        assert_eq!(back.jobs(), m.jobs());
        assert_eq!(back.local_time, m.local_time);
    }

    #[test]
    fn only_the_active_list_runs_and_lists_are_managed() {
        let mut m = module_with(2);
        assert_eq!(m.list_names(), ["Default"]);
        assert!(m.viewing_active());
        m.create_list("Fax").unwrap();
        assert!(m.create_list(" fax ").is_ok(), "names are case sensitive");
        assert!(m.create_list("Fax").is_err(), "duplicate");
        assert!(m.create_list("  ").is_err());
        // "Fax" was created and shown; the planner still has Default's jobs.
        m.select_list(1);
        assert_eq!(m.view_name(), "Fax");
        assert!(!m.viewing_active());
        assert!(m.jobs().is_empty());
        assert_eq!(m.scheduler.jobs.len(), 2, "the active list runs");
        m.save_job(None, job("fax1"));
        assert_eq!(
            m.scheduler.jobs.len(),
            2,
            "a job of another list does not run"
        );
        assert_eq!(m.list_len(1), 1);
        // Activate Fax: its job runs, Default's wait.
        m.activate_view();
        assert_eq!(m.active_name(), "Fax");
        assert_eq!(m.scheduler.jobs.len(), 1);
        assert_eq!(m.scheduler.jobs[0].name(), "fax1");
        assert_eq!(m.list_len(0), 2);
        assert!(m.take_dirty());
        // The active list cannot be deleted; another can.
        assert!(m.delete_list().is_err());
        m.select_list(2);
        m.delete_list().unwrap();
        assert_eq!(m.list_names(), ["Default", "Fax"]);
        assert_eq!(m.active_name(), "Fax");
        // Ids stay unique across lists; the file keeps every list.
        let ids: Vec<u64> = m
            .to_doc()
            .lists
            .iter()
            .flat_map(|l| l.jobs.iter().map(|j| j.id))
            .collect();
        let mut sorted = ids.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(ids.len(), sorted.len(), "{ids:?}");
        let doc = m.to_doc();
        assert_eq!(doc.active, "Fax");
        let back = ScheduleModule::from_doc(doc);
        assert_eq!(back.active_name(), "Fax");
        assert_eq!(back.scheduler.jobs.len(), 1);
        assert_eq!(back.list_len(0), 2);
    }

    #[test]
    fn a_job_moves_to_another_list_and_stays_selected() {
        let mut m = module_with(2);
        m.create_list("Fax").unwrap();
        m.select_list(0);
        m.click_page_row(1);
        let name = m.jobs()[1].name().to_string();
        m.move_job(1, 1);
        assert_eq!(m.view_name(), "Fax", "the view follows the job");
        assert_eq!(m.selected_job().unwrap().name(), name);
        assert_eq!(m.list_len(0), 1);
        assert_eq!(m.scheduler.jobs.len(), 1, "it left the running list");
        m.rename_list("Weather fax").unwrap();
        assert_eq!(m.list_names(), ["Default", "Weather fax"]);
    }

    // ── Groups (0.6.5-b, spec 64) ────────────────────────────────────────

    fn navtex_group() -> Group {
        Group {
            name: "NAVTEX".into(),
            window: crate::schedule::window::Window::new(800, 900, [true; 7]),
            has_end: true,
            ..Group::default()
        }
    }

    fn ids(m: &ScheduleModule, names: &[&str]) -> Vec<u64> {
        names
            .iter()
            .map(|n| m.jobs().iter().find(|j| j.name() == *n).unwrap().id)
            .collect()
    }

    /// "early" 0600, a group 0800-0900 with "a" and "b", "late" 1000.
    fn grouped() -> (ScheduleModule, u64) {
        let mut m = ScheduleModule::default();
        for (n, t) in [("late", 1000), ("a", 100), ("early", 600), ("b", 200)] {
            m.save_job(None, timed(n, t, t + 30));
        }
        let members = ids(&m, &["a", "b"]);
        let g = m.save_group(None, navtex_group(), &members);
        m.take_dirty();
        (m, g)
    }

    #[test]
    fn a_group_sits_by_its_start_with_its_jobs_under_it_and_folds() {
        let (mut m, g) = grouped();
        assert_eq!(names(&m), ["early", "a", "b", "late"]);
        assert_eq!(
            m.rows(),
            vec![
                SchedRow::Job(0, false),
                SchedRow::Group(g),
                SchedRow::Job(1, true),
                SchedRow::Job(2, true),
                SchedRow::Job(3, false),
            ]
        );
        assert_eq!(
            m.selected_row(),
            Some(SchedRow::Group(g)),
            "the new group selected"
        );
        assert_eq!(
            m.jobs()[1].window,
            navtex_group().window,
            "the group's times"
        );
        // ENTER on the group's row folds it; the page's too.
        m.select_field(SchedField::Items);
        assert_eq!(m.enter(), SchedRequest::None);
        assert!(m.group(g).unwrap().folded);
        assert_eq!(m.rows().len(), 3);
        assert!(m.take_dirty(), "folding is saved");
        m.click_page_row(1);
        assert_eq!(m.edit_request(), SchedRequest::EditGroup(g));
        assert_eq!(m.add_request(), SchedRequest::AddTo(g));
        assert_eq!(m.remove_request(), SchedRequest::RemoveGroup(g));
        assert_eq!(m.move_request(), SchedRequest::MoveGroup(g));
        assert_eq!(m.copy_request(), SchedRequest::None);
        m.page_enter();
        assert_eq!(m.rows().len(), 5, "unfolded");
        m.toggle_job();
        assert!(!m.group(g).unwrap().enabled, "F5 switches the group");
        assert!(!m.fires(&m.jobs()[1]));
    }

    #[test]
    fn a_jobs_place_in_its_group_moves_and_the_selection_follows() {
        let (mut m, _) = grouped();
        m.click_page_row(3); // "b"
        assert!(m.move_in_group(-1));
        assert_eq!(names(&m), ["early", "b", "a", "late"]);
        assert_eq!(m.selected_job().unwrap().name(), "b");
        assert!(!m.move_in_group(-1), "already first");
        m.click_page_row(0);
        assert!(!m.move_in_group(1), "not in a group");
        // The order survives a re-sort and a reload.
        let back = ScheduleModule::from_doc(m.to_doc());
        assert_eq!(names(&back), ["early", "b", "a", "late"]);
        assert_eq!(back.groups(), m.groups());
    }

    #[test]
    fn a_job_joins_and_leaves_a_group_in_its_editor() {
        let (mut m, g) = grouped();
        let i = m.jobs().iter().position(|j| j.name() == "late").unwrap();
        let mut late = m.jobs()[i].clone();
        late.group = Some(g);
        m.save_job(Some(i), late);
        assert_eq!(names(&m), ["early", "a", "b", "late"], "last in the group");
        assert_eq!(m.jobs()[3].group, Some(g));
        assert_eq!(m.jobs()[3].window, navtex_group().window);
        // Out (the editor gives it the group's times): back by its time.
        let mut out = m.jobs()[1].clone();
        out.group = None;
        m.save_job(Some(1), out);
        assert_eq!(m.jobs().iter().filter(|j| j.group == Some(g)).count(), 2);
    }

    #[test]
    fn a_group_is_saved_with_its_jobs_ungrouped_or_deleted() {
        let (mut m, g) = grouped();
        // The editor took "a" out and put "late" first.
        let members = ids(&m, &["late", "b"]);
        let mut edited = m.group(g).unwrap().clone();
        edited.window = crate::schedule::window::Window::new(500, 530, [true; 7]);
        assert_eq!(m.save_group(Some(g), edited, &members), g, "same id");
        assert_eq!(names(&m), ["late", "b", "early", "a"]);
        let a = &m.jobs()[3];
        assert_eq!(
            (a.group, a.window.start),
            (None, 800),
            "out with the old times"
        );
        assert!(m.jobs()[0].group == Some(g) && m.jobs()[0].window.start == 500);
        // Ungroup: the jobs stay with its times; Delete: they go.
        let mut m2 = m.clone();
        m2.remove_group(g, false);
        assert!(m2.groups().is_empty());
        assert_eq!(m2.jobs().len(), 4);
        assert!(m2.jobs().iter().all(|j| j.group.is_none()));
        m.remove_group(g, true);
        assert_eq!(names(&m), ["early", "a"]);
        assert!(!m.group_name_taken(" NAVTEX ", None), "gone with it");
    }

    #[test]
    fn a_group_moves_to_another_list_with_its_jobs_and_ids_stay_unique() {
        let (mut m, g) = grouped();
        m.create_list("Other").unwrap();
        m.select_list(0);
        m.move_group(g, 1);
        assert_eq!(m.view_name(), "Other");
        assert_eq!(m.groups().len(), 1);
        assert_eq!(names(&m), ["a", "b"]);
        let ng = m.groups()[0].id;
        assert!(m.jobs().iter().all(|j| j.group == Some(ng)));
        assert_eq!(m.selected_row(), Some(SchedRow::Group(ng)));
        assert_eq!(m.list_len(0), 2);
        assert!(m.scheduler.groups.is_empty(), "it left the running list");
        let doc = m.to_doc();
        let mut all: Vec<u64> = doc
            .lists
            .iter()
            .flat_map(|l| {
                l.jobs
                    .iter()
                    .map(|j| j.id)
                    .chain(l.groups.iter().map(|g| g.id))
            })
            .collect();
        let n = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), n);
        // A job of a group moved alone leaves it.
        m.select_list(1);
        m.move_job(1, 0);
        assert_eq!(m.selected_job().unwrap().group, None);
    }
}
