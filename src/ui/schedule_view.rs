//! Rendering of the Schedule module body and the schedule job editor.
//!
//! Pure functions of the app state drawing into a buffer and recording hit
//! regions: every row, button, checkbox and weekday is a labeled, clickable
//! control ("no hidden shortcuts"). A recording job is drawn in the `accent`
//! role, a switched-off job `dim`, others `text`. The `●` mark is the job in
//! effect: recording (`accent`), or the Tune only job or "Then" target the
//! radio was last set to and still is on (`text`, 0.4.11).
//!
//! Groups (0.6.5-b, spec 64): a group row has ▶ (folded) / ▼ (open), its
//! time, the kinds of its jobs and its name; its jobs are drawn indented
//! under it, without a time of their own.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Widget};

use crate::app::AppState;
use crate::bookmarks::editor::EditorButton;
use crate::schedule::editor::{SchedEditorField, ScheduleEditor};
use crate::schedule::group_editor::{GroupEditor, GroupField, JobButton, JobTool};
use crate::schedule::module::{JOB_ROWS, SchedField, SchedRow};
use crate::schedule::planner::JobState;
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::render::{Tagged, record_spans, untag};
use crate::ui::theme::Theme;

/// Render the Schedule module body inside the module block at `area`.
pub fn render_schedule_contents(
    buf: &mut Buffer,
    area: Rect,
    state: &AppState,
    focused: bool,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let inner = Block::default().borders(Borders::ALL).inner(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let m = &state.schedule;
    let sched = &m.scheduler;
    let w = inner.width as usize;
    let field = m.field();
    let fstyle = |f: SchedField| theme.field_style(focused && field == f, false);
    let mut rows: Vec<Vec<Tagged>> = Vec::new();

    // [Manager]: the module's page (spec 19.2).
    rows.push(vec![(
        Span::styled("[Manager]", fstyle(SchedField::Manager)),
        Some(HitTarget::SchedField(SchedField::Manager)),
    )]);

    // Summary: what records now / what is next.
    let summary = state.sched_summary();
    let sum_style = if sched.current_job().is_some() {
        Style::default().fg(theme.accent)
    } else {
        theme.dim_style()
    };
    rows.push(vec![(Span::styled(summary, sum_style), None)]);

    // Master switch: the state is the button's label; Off stands out.
    let on_t = Some(HitTarget::SchedField(SchedField::Enabled));
    let switch_style = if focused && field == SchedField::Enabled {
        fstyle(SchedField::Enabled)
    } else if sched.enabled {
        theme.field_style(false, false)
    } else {
        Style::default().fg(theme.accent)
    };
    rows.push(vec![
        (
            Span::styled("Scheduler: ", fstyle(SchedField::Enabled)),
            on_t,
        ),
        (
            Span::styled(if sched.enabled { "[On]" } else { "[Off]" }, switch_style),
            on_t,
        ),
    ]);

    // The list shown: `●` when it is the one that runs (spec 19.8).
    let list_t = Some(HitTarget::SchedField(SchedField::List));
    let mut r: Vec<Tagged> = vec![(
        Span::styled(format!("List: {}", m.view_name()), fstyle(SchedField::List)),
        list_t,
    )];
    if m.viewing_active() {
        r.push((
            Span::styled(" ●", Style::default().fg(theme.accent)),
            list_t,
        ));
    } else {
        r.push((Span::styled(" (not active)", theme.dim_style()), list_t));
    }
    rows.push(r);

    // Job rows (windowed).
    let jobs = m.jobs();
    let all_rows = m.rows();
    if all_rows.is_empty() {
        rows.push(vec![(
            Span::styled("(no jobs: [Manager], F2 Add)", theme.dim_style()),
            None,
        )]);
    }
    let inp = state.sched_inputs();
    for (pos, (row_i, row)) in all_rows
        .iter()
        .enumerate()
        .skip(m.scroll())
        .take(JOB_ROWS)
        .enumerate()
    {
        let selected = m.cursor() == Some(row_i);
        let (i, indent) = match *row {
            SchedRow::Job(i, g) => (i, g),
            SchedRow::Group(id) => {
                rows.push(group_row(
                    state,
                    id,
                    pos,
                    selected,
                    focused && field == SchedField::Items,
                    w,
                    theme,
                ));
                continue;
            }
        };
        let job = &jobs[i];
        let recording =
            m.viewing_active() && matches!(sched.job_state(i, &inp), JobState::Active { .. });
        let (mark, mut st) = if recording {
            ('●', Style::default().fg(theme.accent))
        } else if state.sched_is_tuned(i) {
            ('●', theme.text_style())
        } else if job.enabled {
            ('x', theme.text_style())
        } else {
            ('-', theme.dim_style())
        };
        if selected && focused && field == SchedField::Items {
            st = st.add_modifier(Modifier::REVERSED);
        }
        let window = if m.local_time {
            job.window.shifted(state.utc_offset_min)
        } else {
            job.window
        };
        let kind = job.kind_label();
        let muted = if job.mute { 'm' } else { ' ' };
        let clash = if state.sched_clash(i) { '!' } else { ' ' };
        let marker = if selected { '›' } else { ' ' };
        let then = job.after().mark();
        // The VFO's number with more than one VFO (spec 37.7).
        let vfo = if state.radio.vfos().len() > 1 {
            match state.sched_job_vfo(job) {
                Some(n) => format!("{} ", n + 1),
                None if job.is_own() => "J ".to_string(),
                None => "? ".to_string(),
            }
        } else {
            String::new()
        };
        // A group's job: indented, the time is the group's (its row).
        let head = if indent {
            format!("{marker}  {mark} {kind:<2}{muted}{clash}{vfo}")
        } else {
            format!(
                "{marker}{mark} {:<9} {kind:<2}{muted}{clash}{then}{vfo}",
                job.time_label(&window)
            )
        };
        let name_w = w.saturating_sub(head.chars().count());
        let name: String = job.name().chars().take(name_w).collect();
        rows.push(vec![(
            Span::styled(format!("{head}{name:<name_w$}"), st),
            Some(HitTarget::SchedRow(pos)),
        )]);
    }

    // The selected job's (or group's) state (its details are on the page).
    let status = match m.selected_row() {
        Some(SchedRow::Job(i, _)) => state.sched_job_status(i),
        Some(SchedRow::Group(id)) => state.sched_group_status(id),
        None => String::new(),
    };
    rows.push(vec![(Span::styled(status, theme.dim_style()), None)]);

    let mut lines = Vec::new();
    for (y, r) in rows.iter().enumerate() {
        if (y as u16) < inner.height {
            // A whole-row target under field and job rows.
            if let Some((_, Some(t @ (HitTarget::SchedField(_) | HitTarget::SchedRow(_))))) =
                r.first()
            {
                hits.push(Rect::new(inner.x, inner.y + y as u16, inner.width, 1), *t);
            }
            record_spans(hits, inner.x, inner.y + y as u16, inner.width, r);
        }
        lines.push(untag(r));
    }
    ratatui::widgets::Paragraph::new(lines).render(inner, buf);
}

/// A group's row in the panel: `›▼ 0600-0700 RT ↴ NAVTEX watch`, the
/// triangle a target of its own (folds it).
fn group_row(
    state: &AppState,
    id: u64,
    pos: usize,
    selected: bool,
    focused: bool,
    w: usize,
    theme: &Theme,
) -> Vec<Tagged> {
    let m = &state.schedule;
    let Some(g) = m.group(id) else {
        return Vec::new();
    };
    let row_t = Some(HitTarget::SchedRow(pos));
    let shown = if m.local_time {
        g.window.shifted(state.utc_offset_min)
    } else {
        g.window
    };
    let cur = m.scheduler.current_jobs();
    let running =
        m.viewing_active() && m.members(id).iter().any(|i| cur.contains(&m.jobs()[*i].id));
    let mut st = if running {
        Style::default().fg(theme.accent)
    } else if g.enabled {
        theme.text_style()
    } else {
        theme.dim_style()
    };
    if selected && focused {
        st = st.add_modifier(Modifier::REVERSED);
    }
    let marker = if selected { '›' } else { ' ' };
    let tri = if g.folded { '▶' } else { '▼' };
    let then = if g.has_end { g.after.mark() } else { ' ' };
    let off = if g.enabled { ' ' } else { '-' };
    let head = format!(
        " {:<9} {:<2}{off}{then} ",
        g.time_label(&shown),
        g.kinds(m.jobs())
    );
    let name_w = w.saturating_sub(head.chars().count() + 2);
    let name: String = g.name.chars().take(name_w).collect();
    vec![
        (Span::styled(marker.to_string(), st), row_t),
        (
            Span::styled(tri.to_string(), st),
            Some(HitTarget::SchedFold(id)),
        ),
        (Span::styled(format!("{head}{name:<name_w$}"), st), row_t),
    ]
}

/// Width of the editor's label column.
const LABEL_COLS: usize = 11;
/// Editor box width.
const EDITOR_WIDTH: u16 = 60;

/// The editor box's height: the fields, the bookmark's tuning line, the
/// Span line, the hint/error line and the borders.
pub fn editor_height() -> u16 {
    SchedEditorField::ALL.len() as u16 + 5
}

/// Render the schedule editor centered in `area`, recording its hit regions.
pub fn render_sched_editor(
    ed: &ScheduleEditor,
    span: &str,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
    hits: &mut HitMap,
) {
    let fields = SchedEditorField::ALL;
    // Fields + the bookmark's tuning line + Span + the hint/error line +
    // borders.
    let w = EDITOR_WIDTH.min(area.width);
    let h = editor_height().min(area.height);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    hits.push(rect, HitTarget::SchedEdFrame);
    Clear.render(rect, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true))
        .title(ed.title.clone());
    let inner = block.inner(rect);
    block.render(rect, buf);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let value_w = (inner.width as usize).saturating_sub(LABEL_COLS);
    let mut y = inner.y;
    let bottom = inner.y + inner.height.saturating_sub(1);
    for f in fields {
        if y >= bottom {
            break;
        }
        let sel = ed.field() == f;
        let editing = sel && ed.is_editing();
        let style = theme.field_style(sel, editing);
        let row_target = Some(HitTarget::SchedEdField(f));
        let enabled = ed.is_enabled(f);
        let label_style = if enabled {
            theme.field_style(sel, false)
        } else {
            theme.dim_style()
        };
        let mut r: Vec<Tagged> = vec![(
            Span::styled(format!("{:<LABEL_COLS$}", f.label(ed.local)), label_style),
            row_target,
        )];
        let group_note = (!enabled).then(|| ed.group_note(f)).flatten();
        match f {
            // In a group: the group's times, repeat and Then (dim).
            _ if group_note.is_some() => {
                r.push((
                    Span::styled(group_note.unwrap_or_default(), theme.dim_style()),
                    row_target,
                ));
            }
            SchedEditorField::Group => {
                r.push((Span::styled(ed.choice_label(f), style), row_target));
                if ed.can_convert() {
                    r.push((Span::raw("  "), row_target));
                    r.push((
                        Span::styled("[Convert to group]", theme.field_style(false, false)),
                        Some(HitTarget::SchedEdToGroup),
                    ));
                }
            }
            // "Turn VFO off": no bookmark and no center (dim).
            SchedEditorField::Bookmark | SchedEditorField::Center if !enabled => {
                let note = match f {
                    SchedEditorField::Bookmark => "none: turns its VFO off",
                    _ => "not moved",
                };
                r.push((Span::styled(note, theme.dim_style()), row_target));
            }
            // "Tune only": no end and nothing to mute (blank, dim).
            SchedEditorField::End
            | SchedEditorField::Mute
            | SchedEditorField::RecNative
            | SchedEditorField::RecBaseband
            | SchedEditorField::RecDir
            | SchedEditorField::Then
                if !enabled =>
            {
                let off = ed.action == crate::schedule::job::JobAction::Off;
                let note = match f {
                    SchedEditorField::End if off => "     none: turns off at Start".to_string(),
                    SchedEditorField::End => "     none: tunes at Start only".to_string(),
                    SchedEditorField::Then if off => "turn off: it stays off".to_string(),
                    SchedEditorField::Then => "tune only: it stays tuned".to_string(),
                    SchedEditorField::Mute if off => "[ ] turn off: nothing to mute".to_string(),
                    SchedEditorField::Mute => "[ ] tune only: nothing to mute".to_string(),
                    SchedEditorField::RecDir => "-".to_string(),
                    _ => ed.choice_label(f),
                };
                r.push((Span::styled(note, theme.dim_style()), row_target));
            }
            SchedEditorField::Vfo => {
                r.push((Span::styled(ed.choice_label(f), style), row_target));
            }
            SchedEditorField::Center => {
                let st = if ed.center {
                    style
                } else {
                    theme.field_style(sel, false)
                };
                r.push((Span::styled(ed.choice_label(f), st), row_target));
            }
            SchedEditorField::CenterAt if !enabled => {
                r.push((Span::styled("-", theme.dim_style()), row_target));
            }
            SchedEditorField::CenterAt => {
                if ed.center_at.text().is_empty() && !editing {
                    let st = if sel { style } else { theme.dim_style() };
                    r.push((
                        Span::styled(
                            format!(
                                "the bookmark ({} Hz)",
                                crate::schedule::editor::hz_grouped(ed.tuning.frequency_hz)
                            ),
                            st,
                        ),
                        row_target,
                    ));
                } else {
                    for s in
                        crate::ui::bookmark_view::text_spans(&ed.center_at, value_w, style, editing)
                    {
                        r.push((s, row_target));
                    }
                    r.push((Span::styled(" Hz", theme.dim_style()), row_target));
                }
            }
            SchedEditorField::CenterTools => {
                for t in crate::schedule::editor::CenterTool::ALL {
                    let st = if !enabled {
                        theme.dim_style()
                    } else {
                        theme.field_style(sel && ed.center_tool == t, false)
                    };
                    r.push((
                        Span::styled(t.label(), st),
                        Some(HitTarget::SchedEdCenter(t)),
                    ));
                    r.push((Span::raw(" "), row_target));
                }
            }
            SchedEditorField::Bookmark => {
                let text = match &ed.bookmark {
                    Some(b) => format!("{} ({}) [..]", b.name, b.list),
                    None => "(choose) [..]".to_string(),
                };
                r.push((Span::styled(text, style), row_target));
            }
            SchedEditorField::Days => {
                for (i, (label, on)) in ed.day_labels().into_iter().enumerate() {
                    let cur = sel && ed.day_cursor == i;
                    let st = if cur {
                        theme.field_style(true, true)
                    } else if on {
                        theme.field_style(sel, false)
                    } else {
                        theme.dim_style()
                    };
                    r.push((
                        Span::styled(format!("[{}]{label}", if on { 'x' } else { ' ' }), st),
                        Some(HitTarget::SchedEdDay(i)),
                    ));
                    r.push((Span::raw(" "), row_target));
                }
            }
            SchedEditorField::Repeat => {
                r.push((
                    Span::styled(format!("◂ {} ▸", ed.repeat.label()), style),
                    row_target,
                ));
            }
            SchedEditorField::TuneOnly
            | SchedEditorField::TurnOff
            | SchedEditorField::Record
            | SchedEditorField::RecNative
            | SchedEditorField::RecBaseband
            | SchedEditorField::Mute
            | SchedEditorField::Then => {
                r.push((Span::styled(ed.choice_label(f), style), row_target));
            }
            SchedEditorField::RecDir => {
                // the folder's end shows (its last part matters)
                let text = ed.choice_label(f);
                let n = text.chars().count();
                let text = if n > value_w && value_w > 1 {
                    let skip = n - (value_w - 1);
                    format!("…{}", text.chars().skip(skip).collect::<String>())
                } else {
                    text
                };
                let st = if ed.rec_dir.is_empty() && !sel {
                    theme.dim_style()
                } else {
                    style
                };
                r.push((Span::styled(text, st), row_target));
            }
            SchedEditorField::Buttons => {
                r.clear();
                for b in EditorButton::ALL {
                    let st = theme.field_style(sel && ed.button() == b, false);
                    r.push((
                        Span::styled(b.label(), st),
                        Some(HitTarget::SchedEdButton(b)),
                    ));
                    r.push((Span::raw("  "), None));
                }
            }
            SchedEditorField::Start | SchedEditorField::End => {
                if let Some(t) = ed.text(f) {
                    for s in crate::ui::bookmark_view::text_spans(t, value_w, style, editing) {
                        r.push((s, row_target));
                    }
                    let note = if ed.start.text() == "0000" && ed.end.text() == "0000" {
                        " HHMM (all day)"
                    } else {
                        " HHMM"
                    };
                    r.push((Span::styled(note, theme.dim_style()), row_target));
                }
            }
        }
        // The other VFOs at this job's center (read only), above the
        // buttons.
        if f == SchedEditorField::Buttons && y < bottom {
            let line = format!("{:<LABEL_COLS$}{span}", "Span");
            buf.set_line(
                inner.x,
                y,
                &Line::from(Span::styled(line, theme.dim_style())),
                inner.width,
            );
            y += 1;
            if y >= bottom {
                break;
            }
        }
        if f != SchedEditorField::Buttons {
            hits.push(
                Rect::new(inner.x, y, inner.width, 1),
                HitTarget::SchedEdField(f),
            );
        }
        record_spans(hits, inner.x, y, inner.width, &r);
        buf.set_line(inner.x, y, &untag(&r), inner.width);
        y += 1;
        // The chosen bookmark's tuning, under its row (read-only).
        if f == SchedEditorField::Bookmark && y < bottom {
            let t = &ed.tuning;
            let info = match &ed.bookmark {
                Some(_) if enabled => format!(
                    "{:LABEL_COLS$}{} kHz {}",
                    "",
                    crate::ui::bookmark_view::khz_label(t.frequency_hz),
                    t.summary()
                ),
                _ => String::new(),
            };
            buf.set_line(
                inner.x,
                y,
                &Line::from(Span::styled(info, theme.dim_style())),
                inner.width,
            );
            y += 1;
        }
    }
    let (msg, st) = match &ed.error {
        Some(e) => (e.clone(), Style::default().fg(theme.accent)),
        None => (
            "↑↓ field  ENTER edit/pick  ◂▸ change  Esc cancel".to_string(),
            theme.dim_style(),
        ),
    };
    buf.set_line(
        inner.x,
        bottom,
        &Line::from(Span::styled(msg, st)),
        inner.width,
    );
}

/// The group editor's job rows shown at once.
const GROUP_JOB_ROWS: usize = crate::schedule::group_editor::JOB_ROWS;

/// The group editor box's height: the six fields, its jobs (at least a
/// row, at most [`GROUP_JOB_ROWS`]), their buttons, Apply / Cancel, the
/// hint line and the borders.
pub fn group_editor_height(ed: &GroupEditor) -> u16 {
    (6 + ed.members.len().clamp(1, GROUP_JOB_ROWS) + 1 + 1 + 1 + 2) as u16
}

/// Render the group editor centered in `area` (spec 64).
pub fn render_group_editor(
    ed: &GroupEditor,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
    hits: &mut HitMap,
) {
    let w = (EDITOR_WIDTH + 6).min(area.width);
    let h = group_editor_height(ed).min(area.height);
    let rect = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(h) / 2,
        w,
        h,
    );
    hits.push(rect, HitTarget::SchedGrpFrame);
    Clear.render(rect, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true))
        .title(ed.title.clone());
    let inner = block.inner(rect);
    block.render(rect, buf);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let value_w = (inner.width as usize).saturating_sub(LABEL_COLS);
    let bottom = inner.y + inner.height.saturating_sub(1);
    let mut y = inner.y;
    let mut put = |y: u16, r: &[Tagged], whole: Option<HitTarget>, hits: &mut HitMap| {
        if let Some(t) = whole {
            hits.push(Rect::new(inner.x, y, inner.width, 1), t);
        }
        record_spans(hits, inner.x, y, inner.width, r);
        buf.set_line(inner.x, y, &untag(r), inner.width);
    };
    for f in GroupField::ALL {
        if y >= bottom {
            break;
        }
        let sel = ed.field() == f;
        let editing = sel && ed.is_editing();
        let style = theme.field_style(sel, editing);
        let enabled = ed.is_enabled(f);
        let row_target = Some(HitTarget::SchedGrpField(f));
        let label_style = if enabled || f == GroupField::Jobs {
            theme.field_style(sel, false)
        } else {
            theme.dim_style()
        };
        let label = |l: &str| format!("{l:<LABEL_COLS$}");
        match f {
            GroupField::Jobs => {
                if ed.members.is_empty() {
                    let r: Vec<Tagged> = vec![
                        (
                            Span::styled(label(f.label(ed.local)), theme.dim_style()),
                            None,
                        ),
                        (Span::styled("(none yet)", theme.dim_style()), None),
                    ];
                    put(y, &r, None, hits);
                    y += 1;
                    continue;
                }
                let first = ed.job_cursor.saturating_sub(GROUP_JOB_ROWS - 1);
                for (i, m) in ed
                    .members
                    .iter()
                    .enumerate()
                    .skip(first)
                    .take(GROUP_JOB_ROWS)
                {
                    if y >= bottom {
                        break;
                    }
                    let cur = sel && ed.job_cursor == i;
                    let l = if i == first { f.label(ed.local) } else { "" };
                    let tools: usize = JobTool::ALL
                        .iter()
                        .map(|t| t.label().chars().count() + 1)
                        .sum();
                    let text_w = value_w.saturating_sub(tools + 4);
                    let text: String = m.label.chars().take(text_w).collect();
                    let job_t = Some(HitTarget::SchedGrpJob(i));
                    let mut r: Vec<Tagged> = vec![
                        (Span::styled(label(l), label_style), job_t),
                        (
                            Span::styled(
                                format!("{:>2} {text:<text_w$} ", i + 1),
                                theme.field_style(cur, false),
                            ),
                            job_t,
                        ),
                    ];
                    for t in JobTool::ALL {
                        r.push((
                            Span::styled(
                                t.label(),
                                theme.field_style(cur && ed.job_tool == t, false),
                            ),
                            Some(HitTarget::SchedGrpTool(i, t)),
                        ));
                        r.push((Span::raw(" "), job_t));
                    }
                    put(y, &r, job_t, hits);
                    y += 1;
                }
                continue;
            }
            GroupField::JobButtons => {
                let mut r: Vec<Tagged> = vec![(Span::raw(label("")), None)];
                for b in JobButton::ALL {
                    r.push((
                        Span::styled(
                            b.label(),
                            theme.field_style(sel && ed.job_button == b, false),
                        ),
                        Some(HitTarget::SchedGrpJobButton(b)),
                    ));
                    r.push((Span::raw(" "), None));
                }
                put(y, &r, None, hits);
                y += 1;
                continue;
            }
            GroupField::Buttons => {
                let mut r: Vec<Tagged> = Vec::new();
                for b in EditorButton::ALL {
                    r.push((
                        Span::styled(b.label(), theme.field_style(sel && ed.button() == b, false)),
                        Some(HitTarget::SchedGrpButton(b)),
                    ));
                    r.push((Span::raw("  "), None));
                }
                put(y, &r, None, hits);
                y += 1;
                continue;
            }
            _ => {}
        }
        let mut r: Vec<Tagged> = vec![(
            Span::styled(label(f.label(ed.local)), label_style),
            row_target,
        )];
        match f {
            GroupField::Name | GroupField::Start | GroupField::End => {
                if let Some(t) = ed.text(f) {
                    for s in crate::ui::bookmark_view::text_spans(t, value_w, style, editing) {
                        r.push((s, row_target));
                    }
                    let note = match f {
                        GroupField::End => " HHMM (empty: no end, no Record job)",
                        GroupField::Start => " HHMM",
                        _ => "",
                    };
                    r.push((Span::styled(note, theme.dim_style()), row_target));
                }
            }
            GroupField::Days => {
                for (i, (l, on)) in ed.day_labels().into_iter().enumerate() {
                    let cur = sel && ed.day_cursor == i;
                    let st = if cur {
                        theme.field_style(true, true)
                    } else if on {
                        theme.field_style(sel, false)
                    } else {
                        theme.dim_style()
                    };
                    r.push((
                        Span::styled(format!("[{}]{l}", if on { 'x' } else { ' ' }), st),
                        Some(HitTarget::SchedGrpDay(i)),
                    ));
                    r.push((Span::raw(" "), row_target));
                }
            }
            GroupField::Repeat => {
                r.push((
                    Span::styled(format!("◂ {} ▸", ed.repeat.label()), style),
                    row_target,
                ));
            }
            GroupField::Then => {
                let st = if enabled { style } else { theme.dim_style() };
                r.push((Span::styled(ed.then_label(), st), row_target));
            }
            _ => {}
        }
        put(y, &r, row_target, hits);
        y += 1;
    }
    let (msg, st) = match &ed.error {
        Some(e) => (e.clone(), Style::default().fg(theme.accent)),
        None => (
            "↑↓ field  ENTER edit/press  ◂▸ change  Esc cancel".to_string(),
            theme.dim_style(),
        ),
    };
    buf.set_line(
        inner.x,
        bottom,
        &Line::from(Span::styled(msg, st)),
        inner.width,
    );
}
