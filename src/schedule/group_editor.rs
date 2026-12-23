//! The group editor form (0.6.5-b, spec 64; pure).
//!
//! Name, Start, End (empty: none, allowed while no job records), Days,
//! Repeat and Then, then the group's jobs in their order, each with
//! `[▲] [▼] [Out]`, then `[Add job…]` (an ungrouped job of the list) and
//! `[Create job…]` (the app saves the group and opens the job editor with
//! the group chosen), then Apply / Cancel. The same field model as the job
//! editor: Up/Down (TAB) move (through the jobs one by one), ENTER edits or
//! presses, Left/Right change a value or pick a job's button, Esc reverts
//! an edit then cancels. Membership changes take effect on Apply.

use super::group::Group;
use super::job::{After, Repeat};
use super::window::Window;
use crate::bookmarks::editor::EditorButton;
use crate::bookmarks::model::{DAY_LABELS, time_valid};
use crate::ui::text_input::TextInput;

/// The form's fields, in navigation order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupField {
    Name,
    Start,
    End,
    Days,
    Repeat,
    Then,
    /// The jobs (one row each; `job_cursor` says which).
    Jobs,
    /// `[Add job…] [Create job…]`.
    JobButtons,
    Buttons,
}

impl GroupField {
    pub const ALL: [GroupField; 9] = [
        GroupField::Name,
        GroupField::Start,
        GroupField::End,
        GroupField::Days,
        GroupField::Repeat,
        GroupField::Then,
        GroupField::Jobs,
        GroupField::JobButtons,
        GroupField::Buttons,
    ];

    pub fn label(self, local: bool) -> &'static str {
        match self {
            GroupField::Name => "Name",
            GroupField::Start if local => "Start loc",
            GroupField::Start => "Start UTC",
            GroupField::End if local => "End local",
            GroupField::End => "End UTC",
            GroupField::Days => "Days",
            GroupField::Repeat => "Repeat",
            GroupField::Then => "Then",
            GroupField::Jobs => "Jobs",
            GroupField::JobButtons | GroupField::Buttons => "",
        }
    }

    fn is_text(self) -> bool {
        matches!(self, GroupField::Name | GroupField::Start | GroupField::End)
    }
}

/// The buttons on a job's row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobTool {
    Up,
    Down,
    Out,
}

impl JobTool {
    pub const ALL: [JobTool; 3] = [JobTool::Up, JobTool::Down, JobTool::Out];

    pub fn label(self) -> &'static str {
        match self {
            JobTool::Up => "[▲]",
            JobTool::Down => "[▼]",
            JobTool::Out => "[Out]",
        }
    }
}

/// The buttons under the jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobButton {
    Add,
    Create,
}

impl JobButton {
    pub const ALL: [JobButton; 2] = [JobButton::Add, JobButton::Create];

    pub fn label(self) -> &'static str {
        match self {
            JobButton::Add => "[Add job…]",
            JobButton::Create => "[Create job…]",
        }
    }
}

/// What an input did to the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GroupOutcome {
    Open,
    /// Validate with `build()` and save.
    Apply,
    Cancel,
    /// Open the "Then" picker.
    PickThen,
    /// Pick an ungrouped job of the list to add.
    AddJob,
    /// Save the group and open the job editor with it chosen.
    CreateJob,
}

/// A job of the group as the form shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub id: u64,
    /// `T NAVTEX 518 on 2 Nav`.
    pub label: String,
    /// A Record job (needs the group's end).
    pub records: bool,
}

/// Rows of jobs shown at once (the list scrolls).
pub const JOB_ROWS: usize = 6;

/// The group editor form.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupEditor {
    /// The edited group's id, or `None` when adding.
    pub original: Option<u64>,
    pub title: String,
    pub name: TextInput,
    pub start: TextInput,
    /// Empty: no end.
    pub end: TextInput,
    /// Weekdays in the displayed clock (index 0 = Sunday).
    pub days: [bool; 7],
    pub day_cursor: usize,
    pub repeat: Repeat,
    pub after: After,
    /// The jobs and groups "Then" may name: (id, label), not this group's.
    pub after_jobs: Vec<(u64, String)>,
    /// The group's jobs, in order.
    pub members: Vec<Member>,
    pub job_cursor: usize,
    pub job_tool: JobTool,
    pub job_button: JobButton,
    /// Displayed clock's offset from UTC in minutes (0 = UTC).
    pub offset_min: i32,
    pub local: bool,
    /// Carried over from the edited group.
    enabled: bool,
    folded: bool,
    field: GroupField,
    editing: bool,
    button: EditorButton,
    backup: Option<TextInput>,
    pub error: Option<String>,
}

impl GroupEditor {
    /// A form for a new group.
    pub fn new_add(local: bool, offset_min: i32) -> Self {
        Self {
            original: None,
            title: "New group".to_string(),
            name: TextInput::new(""),
            start: TextInput::digits("0000", 4),
            end: TextInput::digits("", 4),
            days: [true; 7],
            day_cursor: 0,
            repeat: Repeat::Weekly,
            after: After::None,
            after_jobs: Vec::new(),
            members: Vec::new(),
            job_cursor: 0,
            job_tool: JobTool::Up,
            job_button: JobButton::Add,
            offset_min: if local { offset_min } else { 0 },
            local,
            enabled: true,
            folded: false,
            field: GroupField::Name,
            editing: false,
            button: EditorButton::Apply,
            backup: None,
            error: None,
        }
    }

    /// A form over group `g` with its jobs `members` (in order).
    pub fn new_edit(g: &Group, members: Vec<Member>, local: bool, offset_min: i32) -> Self {
        let mut e = Self::new_add(local, offset_min);
        e.original = Some(g.id);
        e.title = "Edit group".to_string();
        e.name.set(g.name.clone());
        let w = g.window.shifted(e.offset_min);
        e.start.set(format!("{:04}", w.start));
        e.end.set(if g.has_end {
            format!("{:04}", w.end)
        } else {
            String::new()
        });
        e.days = w.days;
        e.repeat = g.repeat;
        e.after = g.after;
        e.enabled = g.enabled;
        e.folded = g.folded;
        e.members = members;
        e.field = GroupField::Start;
        e
    }

    pub fn field(&self) -> GroupField {
        self.field
    }

    pub fn is_editing(&self) -> bool {
        self.editing
    }

    pub fn button(&self) -> EditorButton {
        self.button
    }

    pub fn text(&self, f: GroupField) -> Option<&TextInput> {
        match f {
            GroupField::Name => Some(&self.name),
            GroupField::Start => Some(&self.start),
            GroupField::End => Some(&self.end),
            _ => None,
        }
    }

    fn text_mut(&mut self, f: GroupField) -> Option<&mut TextInput> {
        match f {
            GroupField::Name => Some(&mut self.name),
            GroupField::Start => Some(&mut self.start),
            GroupField::End => Some(&mut self.end),
            _ => None,
        }
    }

    pub fn day_labels(&self) -> [(&'static str, bool); 7] {
        std::array::from_fn(|i| (DAY_LABELS[i], self.days[i]))
    }

    /// Whether the end is typed (else the group has none).
    fn has_end(&self) -> bool {
        !self.end.text().trim().is_empty()
    }

    /// Whether field `f` can be used: Then needs an end and a Record job;
    /// the jobs' rows need a job.
    pub fn is_enabled(&self, f: GroupField) -> bool {
        match f {
            GroupField::Then => self.has_end() && self.members.iter().any(|m| m.records),
            GroupField::Jobs => !self.members.is_empty(),
            _ => true,
        }
    }

    fn step_field(&mut self, dir: i32) {
        let all = GroupField::ALL;
        let n = all.len() as i32;
        let mut i = all.iter().position(|f| *f == self.field).unwrap_or(0) as i32;
        loop {
            i = (i + dir).rem_euclid(n);
            if self.is_enabled(all[i as usize]) {
                break;
            }
        }
        self.field = all[i as usize];
        if self.field == GroupField::Jobs {
            self.job_cursor = if dir > 0 { 0 } else { self.members.len() - 1 };
        }
    }

    fn finish_edit(&mut self) {
        self.editing = false;
        self.backup = None;
    }

    /// Select `f` (a click), committing an edit of another field.
    pub fn select_field(&mut self, f: GroupField) {
        if !self.is_enabled(f) {
            return;
        }
        if f != self.field {
            self.finish_edit();
        }
        self.field = f;
    }

    /// Select job row `i` (a click).
    pub fn select_job(&mut self, i: usize) {
        if i < self.members.len() {
            self.finish_edit();
            self.field = GroupField::Jobs;
            self.job_cursor = i;
        }
    }

    pub fn up(&mut self) {
        self.finish_edit();
        if self.field == GroupField::Jobs && self.job_cursor > 0 {
            self.job_cursor -= 1;
            return;
        }
        self.step_field(-1);
    }

    pub fn down(&mut self) {
        self.finish_edit();
        if self.field == GroupField::Jobs && self.job_cursor + 1 < self.members.len() {
            self.job_cursor += 1;
            return;
        }
        self.step_field(1);
    }

    pub fn tab(&mut self, forward: bool) {
        if forward { self.down() } else { self.up() }
    }

    /// Left/Right: move the text cursor while editing, else change the
    /// value or move between buttons.
    pub fn horizontal(&mut self, dir: i32) {
        if self.editing {
            let f = self.field;
            if let Some(t) = self.text_mut(f) {
                if dir < 0 { t.left() } else { t.right() }
            }
            return;
        }
        match self.field {
            GroupField::Days => {
                self.day_cursor = (self.day_cursor as i32 + dir).rem_euclid(7) as usize
            }
            GroupField::Repeat => self.repeat = self.repeat.toggled(),
            GroupField::Then => {
                let opts = self.after_options();
                let i = opts.iter().position(|a| *a == self.after).unwrap_or(0) as i32;
                self.after = opts[(i + dir).rem_euclid(opts.len() as i32) as usize];
            }
            GroupField::Jobs => {
                let all = JobTool::ALL;
                let i = all.iter().position(|t| *t == self.job_tool).unwrap_or(0) as i32;
                self.job_tool = all[(i + dir).rem_euclid(all.len() as i32) as usize];
            }
            GroupField::JobButtons => {
                self.job_button = match self.job_button {
                    JobButton::Add => JobButton::Create,
                    JobButton::Create => JobButton::Add,
                }
            }
            GroupField::Buttons => {
                self.button = if self.button == EditorButton::Apply {
                    EditorButton::Cancel
                } else {
                    EditorButton::Apply
                }
            }
            _ => {}
        }
    }

    /// The "Then" choices: None, Previous Tune, the list's jobs and groups.
    pub fn after_options(&self) -> Vec<After> {
        let mut v = vec![After::None, After::PrevTune];
        v.extend(self.after_jobs.iter().map(|(id, _)| After::Job(*id)));
        v
    }

    pub fn after_option_label(&self, a: After) -> String {
        match a {
            After::None => "None: stay".to_string(),
            After::PrevTune => "▲ Previous Tune".to_string(),
            After::Job(id) => match self.after_jobs.iter().find(|(i, _)| *i == id) {
                Some((_, l)) => format!("↴ {l}"),
                None => "↴ (job gone)".to_string(),
            },
        }
    }

    pub fn set_after_index(&mut self, i: usize) {
        if let Some(a) = self.after_options().get(i) {
            self.after = *a;
        }
    }

    /// The Then row's text (dim reasons when it does not apply).
    pub fn then_label(&self) -> String {
        if !self.has_end() {
            "no end: nothing ends".to_string()
        } else if !self.members.iter().any(|m| m.records) {
            "no Record job: nothing ends".to_string()
        } else {
            format!("◂ {} ▸", self.after_option_label(self.after))
        }
    }

    pub fn toggle_day(&mut self, i: usize) {
        if i < 7 {
            self.finish_edit();
            self.field = GroupField::Days;
            self.day_cursor = i;
            self.days[i] = !self.days[i];
        }
    }

    /// Press `t` on job row `i`: move it up / down, or take it out.
    pub fn press_tool(&mut self, i: usize, t: JobTool) {
        if i >= self.members.len() {
            return;
        }
        self.finish_edit();
        self.field = GroupField::Jobs;
        self.job_cursor = i;
        self.job_tool = t;
        match t {
            JobTool::Up => self.move_job(-1),
            JobTool::Down => self.move_job(1),
            JobTool::Out => {
                self.members.remove(i);
                if self.members.is_empty() {
                    self.field = GroupField::JobButtons;
                    self.job_cursor = 0;
                } else {
                    self.job_cursor = i.min(self.members.len() - 1);
                }
            }
        }
    }

    /// Move the selected job up (-1) or down (+1).
    pub fn move_job(&mut self, dir: i32) {
        let i = self.job_cursor;
        let j = i as i32 + dir;
        if self.field == GroupField::Jobs && j >= 0 && (j as usize) < self.members.len() {
            self.members.swap(i, j as usize);
            self.job_cursor = j as usize;
        }
    }

    /// Add job `m` last (from `[Add job…]`).
    pub fn add_member(&mut self, m: Member) {
        if !self.members.iter().any(|x| x.id == m.id) {
            self.members.push(m);
            self.field = GroupField::Jobs;
            self.job_cursor = self.members.len() - 1;
        }
    }

    pub fn press_job_button(&mut self, b: JobButton) -> GroupOutcome {
        self.finish_edit();
        self.field = GroupField::JobButtons;
        self.job_button = b;
        match b {
            JobButton::Add => GroupOutcome::AddJob,
            JobButton::Create => GroupOutcome::CreateJob,
        }
    }

    /// ENTER.
    pub fn enter(&mut self) -> GroupOutcome {
        if self.editing {
            self.finish_edit();
            self.step_field(1);
            return GroupOutcome::Open;
        }
        match self.field {
            GroupField::Days => self.days[self.day_cursor] = !self.days[self.day_cursor],
            GroupField::Repeat => self.repeat = self.repeat.toggled(),
            GroupField::Then => return GroupOutcome::PickThen,
            GroupField::Jobs => self.press_tool(self.job_cursor, self.job_tool),
            GroupField::JobButtons => return self.press_job_button(self.job_button),
            GroupField::Buttons => return self.press(self.button),
            f => self.begin_text_edit(f),
        }
        GroupOutcome::Open
    }

    pub fn begin_text_edit(&mut self, f: GroupField) {
        self.select_field(f);
        if let Some(t) = self.text_mut(f) {
            t.select_all();
            let snapshot = t.clone();
            self.backup = Some(snapshot);
            self.editing = true;
        }
    }

    pub fn press(&mut self, b: EditorButton) -> GroupOutcome {
        self.finish_edit();
        self.field = GroupField::Buttons;
        self.button = b;
        match b {
            EditorButton::Apply => GroupOutcome::Apply,
            EditorButton::Cancel => GroupOutcome::Cancel,
        }
    }

    /// Esc: revert the field being edited, or cancel the form.
    pub fn escape(&mut self) -> GroupOutcome {
        if !self.editing {
            return GroupOutcome::Cancel;
        }
        self.editing = false;
        if let Some(b) = self.backup.take() {
            let f = self.field;
            if let Some(t) = self.text_mut(f) {
                *t = b;
            }
        }
        GroupOutcome::Open
    }

    /// A printable character: typed into a text field ("type to edit");
    /// Space toggles the weekday under the cursor.
    pub fn type_char(&mut self, c: char) {
        if !self.editing {
            match self.field {
                f if f.is_text() => self.begin_text_edit(f),
                GroupField::Days if c == ' ' => {
                    self.days[self.day_cursor] = !self.days[self.day_cursor];
                    return;
                }
                _ => return,
            }
        }
        let f = self.field;
        if let Some(t) = self.text_mut(f) {
            t.insert(c);
        }
    }

    pub fn backspace(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.backspace();
        }
    }

    pub fn delete(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.delete();
        }
    }

    pub fn home(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.home();
        }
    }

    pub fn end_key(&mut self) {
        let f = self.field;
        if self.editing
            && let Some(t) = self.text_mut(f)
        {
            t.end();
        }
    }

    /// The job ids in their order.
    pub fn member_ids(&self) -> Vec<u64> {
        self.members.iter().map(|m| m.id).collect()
    }

    /// Validate and build the group (id 0: the module assigns or keeps
    /// it), its window back in UTC. The name's uniqueness is the module's.
    pub fn build(&self) -> Result<Group, String> {
        let name = self.name.text().trim();
        if name.is_empty() {
            return Err("A group needs a name".into());
        }
        let time = |t: &TextInput, what: &str| -> Result<u16, String> {
            t.text()
                .trim()
                .parse::<u16>()
                .ok()
                .filter(|v| time_valid(*v))
                .ok_or(format!("{what} must be a time HHMM (0000..2359)"))
        };
        let start = time(&self.start, "Start")?;
        let has_end = self.has_end();
        if !has_end && self.members.iter().any(|m| m.records) {
            return Err("A Record job needs the group's End".into());
        }
        let end = if has_end {
            time(&self.end, "End")?
        } else {
            Window::new(start, start, self.days).first_minute().end
        };
        if has_end && start == end && start != 0 {
            return Err("Start and end must differ (0000-0000 = all day)".into());
        }
        if !self.days.iter().any(|d| *d) {
            return Err("Check at least one day".into());
        }
        let after = if has_end && self.members.iter().any(|m| m.records) {
            self.after
        } else {
            After::None
        };
        Ok(Group {
            id: 0,
            name: name.to_string(),
            enabled: self.enabled,
            window: Window::new(start, end, self.days).shifted(-self.offset_min),
            has_end,
            repeat: self.repeat,
            after,
            folded: self.folded,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: u64, records: bool) -> Member {
        Member {
            id,
            label: format!("job {id}"),
            records,
        }
    }

    fn typed(ed: &mut GroupEditor, f: GroupField, text: &str) {
        ed.begin_text_edit(f);
        for c in text.chars() {
            ed.type_char(c);
        }
        ed.enter();
    }

    #[test]
    fn a_name_is_required_and_a_record_job_needs_the_end() {
        let mut ed = GroupEditor::new_add(false, 0);
        assert_eq!(ed.build().unwrap_err(), "A group needs a name");
        typed(&mut ed, GroupField::Name, "NAVTEX");
        typed(&mut ed, GroupField::Start, "0600");
        let g = ed.build().unwrap();
        assert!(!g.has_end, "tune only: no end needed");
        assert_eq!(g.fire_window().start, 600);
        ed.add_member(member(5, true));
        assert_eq!(
            ed.build().unwrap_err(),
            "A Record job needs the group's End"
        );
        assert!(!ed.is_enabled(GroupField::Then), "no end: no Then");
        typed(&mut ed, GroupField::End, "0700");
        assert!(ed.is_enabled(GroupField::Then));
        ed.after = After::PrevTune;
        let g = ed.build().unwrap();
        assert!(g.has_end);
        assert_eq!((g.window.start, g.window.end), (600, 700));
        assert_eq!(g.after, After::PrevTune);
    }

    #[test]
    fn local_times_are_stored_in_utc_and_shown_back() {
        let mut ed = GroupEditor::new_add(true, 120);
        typed(&mut ed, GroupField::Name, "G");
        typed(&mut ed, GroupField::Start, "0800");
        typed(&mut ed, GroupField::End, "0900");
        let g = ed.build().unwrap();
        assert_eq!((g.window.start, g.window.end), (600, 700));
        let back = GroupEditor::new_edit(&Group { id: 3, ..g }, vec![], true, 120);
        assert_eq!((back.start.text(), back.end.text()), ("0800", "0900"));
        assert_eq!(back.original, Some(3));
    }

    #[test]
    fn jobs_are_ordered_taken_out_and_walked_one_by_one() {
        let mut ed = GroupEditor::new_add(false, 0);
        for i in 1..=3 {
            ed.add_member(member(i, false));
        }
        assert_eq!((ed.field(), ed.job_cursor), (GroupField::Jobs, 2));
        ed.press_tool(2, JobTool::Up);
        assert_eq!(ed.member_ids(), [1, 3, 2]);
        assert_eq!(ed.job_cursor, 1, "the cursor follows the job");
        ed.up();
        assert_eq!(ed.job_cursor, 0);
        ed.up();
        assert_eq!(ed.field(), GroupField::Repeat, "Then skipped: no end");
        ed.down();
        assert_eq!((ed.field(), ed.job_cursor), (GroupField::Jobs, 0));
        ed.horizontal(1);
        ed.horizontal(1);
        assert_eq!(ed.job_tool, JobTool::Out);
        ed.enter();
        assert_eq!(ed.member_ids(), [3, 2]);
        ed.press_tool(0, JobTool::Out);
        ed.press_tool(0, JobTool::Out);
        assert!(ed.members.is_empty());
        assert_eq!(ed.field(), GroupField::JobButtons);
        assert_eq!(ed.enter(), GroupOutcome::AddJob);
        ed.horizontal(1);
        assert_eq!(ed.enter(), GroupOutcome::CreateJob);
    }
}
