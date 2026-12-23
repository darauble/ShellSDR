//! Groups of scheduled jobs (0.6.5-b, spec 64).
//!
//! A group holds the time (start, an optional end, days, Once / Weekly),
//! an On/Off switch and a "Then"; its jobs say only what to do. A job in a
//! group keeps copies of the group's window and repeat ([`Group::mirror`]),
//! so the planner and older builds see its times; its own Then is unused.
//! The order of a group's jobs is their order in the list, which the
//! planner keeps when they start together.

use serde::{Deserialize, Serialize};

use super::job::{After, Job, Repeat};
use super::window::Window;

/// A named group of jobs in a schedule list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    /// Shares the id space of the list's jobs (a Then names either).
    pub id: u64,
    pub name: String,
    pub enabled: bool,
    /// UTC; without an end, `end` is the start's next minute.
    pub window: Window,
    /// Whether the end is set (required with a Record job).
    pub has_end: bool,
    pub repeat: Repeat,
    /// What its Record jobs leave the radio on when the group ends.
    pub after: After,
    /// Its jobs hidden in the panel and the page.
    pub folded: bool,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            id: 0,
            name: String::new(),
            enabled: true,
            window: Window::new(0, 1, [true; 7]),
            has_end: false,
            repeat: Repeat::Weekly,
            after: After::None,
            folded: false,
        }
    }
}

impl Group {
    /// When the group fires: its window, or only the start minute without
    /// an end.
    pub fn fire_window(&self) -> Window {
        if self.has_end {
            self.window
        } else {
            self.window.first_minute()
        }
    }

    /// "0600-0700", "0600" without an end (`w`: the window in the shown
    /// clock).
    pub fn time_label(&self, w: &Window) -> String {
        if self.has_end {
            w.time_label()
        } else {
            format!("{:04}", w.start)
        }
    }

    /// Give job `j` the group's window and repeat (its copies) and drop its
    /// own Then.
    pub fn mirror(&self, j: &mut Job) {
        j.group = Some(self.id);
        j.window = self.window;
        j.repeat = self.repeat;
        j.after = After::None;
    }

    /// A job leaves the group: it keeps the group's times, and a Record
    /// job takes the group's Then.
    pub fn release(&self, j: &mut Job) {
        j.group = None;
        j.window = self.window;
        j.repeat = self.repeat;
        j.after = if j.records() && !j.is_own() {
            self.after
        } else {
            After::None
        };
    }

    /// The kinds of its jobs in list order, each once: "NT", "TO".
    pub fn kinds(&self, jobs: &[Job]) -> String {
        let mut out = String::new();
        for j in jobs.iter().filter(|j| j.group == Some(self.id)) {
            let k = match j.action {
                super::job::JobAction::Record => 'R',
                super::job::JobAction::Tune => 'T',
                super::job::JobAction::Off => 'O',
            };
            if !out.contains(k) {
                out.push(k);
            }
        }
        out
    }
}

/// The group of `job` in `groups`, if it has one.
pub fn group_of<'a>(job: &Job, groups: &'a [Group]) -> Option<&'a Group> {
    let id = job.group?;
    groups.iter().find(|g| g.id == id)
}

/// Whether `job` may fire: its own switch and type, and its group's switch.
pub fn fires(job: &Job, groups: &[Group]) -> bool {
    job.can_fire() && group_of(job, groups).is_none_or(|g| g.enabled)
}

/// What job `job` leaves the radio on when it ends: a job in a group the
/// group's Then (Record jobs only, not with a VFO of their own), else its
/// own.
pub fn after_of(job: &Job, groups: &[Group]) -> After {
    match group_of(job, groups) {
        Some(g) if job.records() && !job.is_own() => g.after,
        Some(_) => After::None,
        None => job.after(),
    }
}

/// Bring the jobs to their groups: a job naming a group that is not there
/// loses it; the others get the group's window and repeat again. Whether
/// anything changed.
pub fn normalize(jobs: &mut [Job], groups: &[Group]) -> bool {
    let mut changed = false;
    for j in jobs.iter_mut() {
        let Some(id) = j.group else { continue };
        match groups.iter().find(|g| g.id == id) {
            Some(g) => {
                let before = j.clone();
                g.mirror(j);
                changed |= *j != before;
            }
            None => {
                j.group = None;
                changed = true;
            }
        }
    }
    changed
}

/// One entry of a list in its shown order: a job alone, or a group with
/// its jobs (indices into the jobs, in their order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Job(usize),
    Group(u64, Vec<usize>),
}

/// The blocks of a list ordered by their shown start, then end (stable:
/// equal times keep the order they come in, groups with no job after the
/// jobs). `offset`: the shown clock's offset from UTC in minutes.
pub fn blocks(jobs: &[Job], groups: &[Group], offset: i32) -> Vec<Block> {
    let mut out: Vec<(u16, u16, Block)> = Vec::new();
    let key = |w: &Window| {
        let s = w.shifted(offset);
        (s.start, s.end)
    };
    for (i, j) in jobs.iter().enumerate() {
        match group_of(j, groups) {
            Some(g) => {
                if let Some((.., Block::Group(_, v))) = out
                    .iter_mut()
                    .find(|(.., b)| matches!(b, Block::Group(id, _) if *id == g.id))
                {
                    v.push(i);
                } else {
                    let (s, e) = key(&g.fire_window());
                    out.push((s, e, Block::Group(g.id, vec![i])));
                }
            }
            None => {
                let (s, e) = key(&j.window);
                out.push((s, e, Block::Job(i)));
            }
        }
    }
    for g in groups {
        if !out
            .iter()
            .any(|(.., b)| matches!(b, Block::Group(id, _) if *id == g.id))
        {
            let (s, e) = key(&g.fire_window());
            out.push((s, e, Block::Group(g.id, Vec::new())));
        }
    }
    out.sort_by_key(|(s, e, _)| (*s, *e));
    out.into_iter().map(|(.., b)| b).collect()
}

/// Order `jobs` as [`blocks`] shows them: by time, a group's jobs together
/// in their order.
pub fn sort_jobs(jobs: &mut Vec<Job>, groups: &[Group], offset: i32) {
    let order: Vec<usize> = blocks(jobs, groups, offset)
        .into_iter()
        .flat_map(|b| match b {
            Block::Job(i) => vec![i],
            Block::Group(_, v) => v,
        })
        .collect();
    let mut old: Vec<Option<Job>> = std::mem::take(jobs).into_iter().map(Some).collect();
    *jobs = order.into_iter().filter_map(|i| old[i].take()).collect();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schedule::job::JobAction;

    fn job(id: u64, start: u16, end: u16) -> Job {
        Job {
            id,
            window: Window::new(start, end, [true; 7]),
            ..Job::default()
        }
    }

    fn group(id: u64, start: u16, end: Option<u16>) -> Group {
        Group {
            id,
            name: format!("G{id}"),
            window: match end {
                Some(e) => Window::new(start, e, [true; 7]),
                None => Window::new(start, start, [true; 7]).first_minute(),
            },
            has_end: end.is_some(),
            ..Group::default()
        }
    }

    fn in_group(mut j: Job, g: &Group) -> Job {
        g.mirror(&mut j);
        j
    }

    #[test]
    fn a_groups_jobs_sit_together_by_the_groups_start_in_their_order() {
        let g = group(10, 700, Some(800));
        let mut jobs = vec![
            in_group(job(2, 0, 0), &g),
            job(1, 900, 930),
            job(3, 600, 630),
            in_group(job(4, 0, 0), &g),
        ];
        let mut empty = group(11, 500, None);
        empty.name = "E".into();
        let groups = vec![g.clone(), empty];
        sort_jobs(&mut jobs, &groups, 0);
        let ids: Vec<u64> = jobs.iter().map(|j| j.id).collect();
        assert_eq!(ids, [3, 2, 4, 1], "the group's order kept");
        assert_eq!(
            blocks(&jobs, &groups, 0),
            vec![
                Block::Group(11, vec![]),
                Block::Job(0),
                Block::Group(10, vec![1, 2]),
                Block::Job(3),
            ]
        );
        assert_eq!(jobs[1].window, g.window, "the copies of the group's window");
    }

    #[test]
    fn leaving_a_group_keeps_its_times_and_a_record_job_takes_its_then() {
        let mut g = group(10, 700, Some(800));
        g.after = After::PrevTune;
        g.repeat = Repeat::Once;
        let mut rec = in_group(job(1, 0, 0), &g);
        assert_eq!(rec.after, After::None);
        assert_eq!(after_of(&rec, std::slice::from_ref(&g)), After::PrevTune);
        g.release(&mut rec);
        assert_eq!(
            (rec.group, rec.window, rec.repeat),
            (None, g.window, Repeat::Once)
        );
        assert_eq!(rec.after, After::PrevTune);
        let mut tune = in_group(
            Job {
                action: JobAction::Tune,
                ..job(2, 0, 0)
            },
            &g,
        );
        assert_eq!(after_of(&tune, std::slice::from_ref(&g)), After::None);
        g.release(&mut tune);
        assert_eq!(tune.after, After::None);
    }

    #[test]
    fn normalize_refreshes_the_copies_and_drops_a_missing_group() {
        let g = group(10, 700, Some(800));
        let mut jobs = vec![in_group(job(1, 0, 0), &g), job(2, 100, 200)];
        jobs[0].window = Window::new(1, 2, [true; 7]);
        jobs[1].group = Some(99);
        assert!(normalize(&mut jobs, std::slice::from_ref(&g)));
        assert_eq!(jobs[0].window, g.window);
        assert_eq!(jobs[1].group, None);
        assert!(!normalize(&mut jobs, &[g]));
    }

    #[test]
    fn a_switched_off_group_keeps_its_jobs_from_firing() {
        let mut g = group(10, 700, None);
        let j = in_group(job(1, 0, 0), &g);
        assert!(fires(&j, std::slice::from_ref(&g)));
        g.enabled = false;
        assert!(!fires(&j, &[g]));
        assert_eq!(
            group(1, 700, None).time_label(&group(1, 700, None).window),
            "0700"
        );
    }
}
