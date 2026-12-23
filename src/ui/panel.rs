//! Left-panel content measurement and focused-field mapping (pure).
//!
//! Step 3.6b. Computes each module's natural height (header + content, or just
//! the header when collapsed) and the absolute virtual row span of the
//! currently focused field, so the scroll logic can keep the focused field in
//! view. Pure functions of `AppState`, unit-tested without a terminal.

use crate::app::AppState;
use crate::ui::nav::Focus;
use crate::ui::scroll::Span;

/// Rows a bordered block spends on its frame (top + bottom border).
const BORDER_ROWS: u16 = 2;
/// Height of a collapsed module: its title line alone (0.4.16).
pub const COLLAPSED_HEIGHT: u16 = 1;

/// Number of content lines the Source module renders (its kind's rows and
/// the sharing rows).
fn source_content_lines(state: &AppState) -> u16 {
    state.source.content_rows()
}

/// The height of each VFO's block (1.0.0, spec 37.3): its title line when
/// folded, else the frame and one row per visible field (the name is in
/// the title).
pub fn vfo_block_heights(state: &AppState) -> Vec<u16> {
    let r = &state.radio;
    (0..r.vfos().len())
        .map(|i| {
            if r.vfos()[i].collapsed {
                COLLAPSED_HEIGHT
            } else if i == r.active_index() {
                BORDER_ROWS + r.content_rows()
            } else {
                BORDER_ROWS + r.viewed_as(i).content_rows()
            }
        })
        .collect()
}

/// Content rows above the bookmark rows: List, list buttons, bookmark
/// buttons, strip rows, sort, find (one row each, in `BookmarkField` order).
pub const BOOKMARK_HEADER_ROWS: u16 = 3;

/// Number of content lines the Bookmarks module renders: the header rows,
/// the bookmark window, and the selected bookmark's details line.
fn bookmarks_content_lines(state: &AppState) -> u16 {
    BOOKMARK_HEADER_ROWS + state.bookmarks.window_rows() as u16 + 1
}

/// Content rows above the job rows: `[Manager]`, the summary, On/Off, List.
pub const SCHEDULE_HEADER_ROWS: u16 = 4;

/// Number of content lines the Schedule module renders: the header rows, the
/// job window (at least one row for the "(no jobs)" note), and the selected
/// job's state.
fn schedule_content_lines(state: &AppState) -> u16 {
    let jobs = state
        .schedule
        .rows()
        .len()
        .clamp(1, crate::schedule::module::JOB_ROWS) as u16;
    SCHEDULE_HEADER_ROWS + jobs + 1
}

pub use crate::ui::nav::MODULES;

/// A numbered place in the left panel (Ctrl+number, spec 68): a module,
/// or one VFO's block of the Radio module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Module(Focus),
    Vfo(usize),
}

/// The panel's places from the top, folded or not: each VFO is one of its
/// own; while arranging the Radio module is one line, so one place.
pub fn panel_slots(state: &AppState) -> Vec<Slot> {
    let mut v = Vec::new();
    for f in state.nav.order {
        if f == Focus::Radio && state.arrange.is_none() {
            v.extend((0..state.radio.vfos().len()).map(Slot::Vfo));
        } else {
            v.push(Slot::Module(f));
        }
    }
    v
}

/// The number of place `s` from the top (1-based), shown in its title
/// while Ctrl is held.
pub fn slot_number(state: &AppState, s: Slot) -> Option<usize> {
    panel_slots(state)
        .iter()
        .position(|x| *x == s)
        .map(|i| i + 1)
}

/// A module's place in the panel's order (and in the arrays below).
pub fn slot(state: &AppState, f: Focus) -> usize {
    state.nav.order.iter().position(|x| *x == f).unwrap_or(0)
}

/// Whether module `f` is folded (all of them while arranging, spec 55).
pub fn is_collapsed(state: &AppState, f: Focus) -> bool {
    if state.arrange.is_some() {
        return true;
    }
    let c = state.nav.collapsed;
    match f {
        Focus::Source => c.source,
        Focus::Radio => state.radio.active().collapsed,
        Focus::Bookmarks => c.bookmarks,
        Focus::Stations => c.stations,
        Focus::Schedule => c.schedule,
        Focus::Report => c.report,
        Focus::Bandplan => c.bandplan,
        Focus::Global | Focus::WorkArea => false,
    }
}

/// Natural heights of the left-panel modules in the panel's order,
/// honoring the collapsed flags. While arranging each is its title line,
/// the Radio module's VFOs too.
pub fn module_heights(state: &AppState) -> [u16; MODULES] {
    state.nav.order.map(|f| {
        if state.arrange.is_some() {
            return COLLAPSED_HEIGHT;
        }
        if f == Focus::Radio {
            return vfo_block_heights(state).iter().sum();
        }
        if is_collapsed(state, f) {
            return COLLAPSED_HEIGHT;
        }
        BORDER_ROWS
            + match f {
                Focus::Source => source_content_lines(state),
                Focus::Bookmarks => bookmarks_content_lines(state),
                Focus::Stations => crate::eibi::module::MODULE_ROWS,
                Focus::Schedule => schedule_content_lines(state),
                Focus::Report => crate::ui::report_view::panel_rows(state).len() as u16,
                Focus::Bandplan => crate::bandplan::MODULE_ROWS,
                _ => 0,
            }
    })
}

/// The virtual start row of each module (prefix sums of the heights).
pub fn module_starts(heights: &[u16; MODULES]) -> [u16; MODULES] {
    let mut starts = [0; MODULES];
    for i in 1..MODULES {
        starts[i] = starts[i - 1] + heights[i - 1];
    }
    starts
}

/// The absolute virtual row span of the focused element, used to keep it in
/// view. For the Radio module this is the focused *field's* row (so a module
/// taller than the viewport still scrolls the field into view); for other
/// modules it is the whole module (so TAB brings the module into view).
pub fn focused_span(state: &AppState) -> Span {
    let heights = module_heights(state);
    let starts = module_starts(&heights);
    let slot = |f: Focus| slot(state, f);
    if state.arrange.is_some() && state.nav.focus.is_module() {
        return Span::new(starts[slot(state.nav.focus)], COLLAPSED_HEIGHT);
    }
    match state.nav.focus {
        Focus::Global | Focus::WorkArea => Span { start: 0, end: 0 },
        Focus::Source => {
            if state.nav.collapsed.source {
                return Span::new(starts[slot(Focus::Source)], heights[slot(Focus::Source)]);
            }
            // Inside the Source block: border(1) + the field's content row.
            let idx = state.source.field_row(state.source.field());
            let field_row = starts[slot(Focus::Source)] + 1 /*top border*/ + idx;
            Span::new(field_row, 1)
        }
        Focus::Bookmarks => {
            use crate::bookmarks::manager::BookmarkField;
            if state.nav.collapsed.bookmarks {
                return Span::new(
                    starts[slot(Focus::Bookmarks)],
                    heights[slot(Focus::Bookmarks)],
                );
            }
            let bm = &state.bookmarks;
            let row = match bm.field() {
                BookmarkField::Items => {
                    let visible = bm
                        .cursor()
                        .filter(|c| *c >= bm.scroll())
                        .map_or(0, |c| c - bm.scroll());
                    BOOKMARK_HEADER_ROWS as usize + visible
                }
                f => f.row(),
            } as u16;
            Span::new(starts[slot(Focus::Bookmarks)] + 1 /*top border*/ + row, 1)
        }
        Focus::Schedule => {
            use crate::schedule::module::SchedField;
            if state.nav.collapsed.schedule {
                return Span::new(
                    starts[slot(Focus::Schedule)],
                    heights[slot(Focus::Schedule)],
                );
            }
            let m = &state.schedule;
            // Row 0 is [Manager], row 1 the summary line; fields follow.
            let row = match m.field() {
                SchedField::Manager => 0,
                SchedField::Enabled => 2,
                SchedField::List => 3,
                SchedField::Items => {
                    let visible = m
                        .cursor()
                        .filter(|c| *c >= m.scroll())
                        .map_or(0, |c| c - m.scroll());
                    SCHEDULE_HEADER_ROWS + visible as u16
                }
            };
            Span::new(starts[slot(Focus::Schedule)] + 1 /*top border*/ + row, 1)
        }
        Focus::Report => {
            if state.nav.collapsed.report {
                return Span::new(starts[slot(Focus::Report)], heights[slot(Focus::Report)]);
            }
            // Its only control is the `[Report]` button on the first row.
            Span::new(starts[slot(Focus::Report)] + 1, 1)
        }
        Focus::Bandplan => {
            if state.nav.collapsed.bandplan {
                return Span::new(
                    starts[slot(Focus::Bandplan)],
                    heights[slot(Focus::Bandplan)],
                );
            }
            Span::new(
                starts[slot(Focus::Bandplan)] + 1 + state.bandplan.field.row(),
                1,
            )
        }
        Focus::Stations => {
            use crate::eibi::module::StationsField;
            if state.nav.collapsed.stations {
                return Span::new(
                    starts[slot(Focus::Stations)],
                    heights[slot(Focus::Stations)],
                );
            }
            let m = &state.stations;
            let row = match m.field() {
                StationsField::Buttons => 0,
                StationsField::Checks => 1,
                StationsField::Find => 2,
                StationsField::Items => 4 + m.cursor().saturating_sub(m.scroll()) as u16,
            };
            Span::new(starts[slot(Focus::Stations)] + 1 + row, 1)
        }
        Focus::Radio => {
            // The active VFO's block, after the blocks above it.
            let blocks = vfo_block_heights(state);
            let a = state.radio.active_index();
            let start = starts[slot(Focus::Radio)] + blocks[..a].iter().sum::<u16>();
            if state.radio.active().collapsed {
                return Span::new(start, COLLAPSED_HEIGHT);
            }
            let (row, rows) = state.radio.field_span(state.radio.field());
            Span::new(start + 1 /*top border*/ + row, rows)
        }
    }
}

/// The index of the active field within the Radio block, if focused there.
#[allow(dead_code)]
pub fn radio_field_index(state: &AppState) -> Option<usize> {
    if state.nav.focus != Focus::Radio {
        return None;
    }
    state
        .radio
        .visible_fields()
        .iter()
        .position(|f| *f == state.radio.field())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::nav::NavKey;

    #[test]
    fn collapsed_module_is_header_height() {
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Source;
        s.on_nav(NavKey::Collapse);
        let h = module_heights(&s);
        assert_eq!(h[0], COLLAPSED_HEIGHT, "collapsed Source is header-height");
    }

    #[test]
    fn expanded_radio_height_tracks_field_count() {
        let s = AppState::with_mock_source();
        // Voice's Mode takes three rows of radio buttons (spec 59.7).
        let fields = s.radio.visible_fields().len() as u16 + 2;
        assert_eq!(s.radio.content_rows(), fields);
        let h = module_heights(&s);
        // border(2) + fields (the name is in the title).
        assert_eq!(h[1], BORDER_ROWS + fields);
    }

    #[test]
    fn module_starts_are_prefix_sums() {
        let s = AppState::with_mock_source();
        let h = module_heights(&s);
        let starts = module_starts(&h);
        assert_eq!(starts[0], 0);
        assert_eq!(starts[1], h[0]);
        assert_eq!(starts[2], h[0] + h[1]);
    }

    #[test]
    fn stations_come_right_after_bookmarks() {
        let mut s = AppState::with_mock_source();
        let h = module_heights(&s);
        let starts = module_starts(&h);
        let b = slot(&s, Focus::Bookmarks);
        assert_eq!(slot(&s, Focus::Stations), b + 1);
        assert_eq!(starts[b + 1], starts[b] + h[b]);
        s.nav.focus = Focus::Stations;
        assert_eq!(focused_span(&s).start, starts[b + 1] + 1, "its first row");
    }

    #[test]
    fn focused_field_span_advances_with_field_cursor() {
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Radio;
        let first = focused_span(&s);
        // Move the field cursor down one; the focused span should move down.
        s.radio.field_next();
        let second = focused_span(&s);
        assert_eq!(
            second.start,
            first.start + 1,
            "field span tracks the cursor"
        );
        assert_eq!(second.end, second.start + 1);
    }

    #[test]
    fn bookmarks_height_and_focused_row_follow_the_selection() {
        use crate::bookmarks::manager::BookmarkField;
        use crate::bookmarks::model::{Bookmark, BookmarkList, BookmarkStore};
        let mut list = BookmarkList::new("L");
        list.bookmarks = (0..3)
            .map(|i| Bookmark {
                name: format!("B{i}"),
                frequency_hz: 1_000 + i,
                ..Bookmark::default()
            })
            .collect();
        let mut s = AppState::with_mock_source();
        s.bookmarks = crate::bookmarks::manager::BookmarkManager::new(BookmarkStore {
            lists: vec![list],
            ..BookmarkStore::default()
        });
        let h = module_heights(&s);
        // border(2) + 3 header rows + 3 bookmark rows + details line.
        assert_eq!(h[slot(&s, Focus::Bookmarks)], BORDER_ROWS + 3 + 3 + 1);
        s.nav.focus = Focus::Bookmarks;
        let start = module_starts(&h)[slot(&s, Focus::Bookmarks)];
        assert_eq!(focused_span(&s).start, start + 1 + 3, "first bookmark row");
        s.bookmarks.down();
        assert_eq!(focused_span(&s).start, start + 1 + 4);
        s.bookmarks.select_field(BookmarkField::Find);
        assert_eq!(focused_span(&s).start, start + 1 + 2);
        s.bookmarks.select_field(BookmarkField::Manager);
        assert_eq!(
            focused_span(&s).start,
            start + 1,
            "[Manager] is the first row"
        );
    }

    #[test]
    fn focused_span_of_source_tracks_the_field() {
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Source;
        let first = focused_span(&s);
        // Cursor starts on Kind (row 0 inside the block): border(1) + 0.
        assert_eq!(first.start, 1);
        assert_eq!(first.end, 2);
        // Move to the next field; the span advances one row.
        s.source.field_next();
        let second = focused_span(&s);
        assert_eq!(
            second.start,
            first.start + 1,
            "source field span tracks cursor"
        );
    }
}
