//! The Stations module in the left panel (spec 54.3): the buttons, Find,
//! the stations at the active VFO's frequency with their distance, the
//! selected one's languages and times, the schedule's status.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::{Block, Borders};

use crate::app::AppState;
use crate::eibi::OnAir;
use crate::eibi::module::{LIST_ROWS, Shown, StationsButton, StationsField, StationsModule};
use crate::ui::bookmark_view::{khz_label, text_spans};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::render::{Tagged, record_spans, untag};
use crate::ui::theme::Theme;

/// The folded module's summary: the first station of the list, or Off.
pub fn folded_summary(state: &AppState) -> String {
    let m = &state.stations;
    if !m.cfg.on {
        return "Off".into();
    }
    m.data.as_ref().zip(m.shown().first()).map_or_else(
        || "-".into(),
        |(d, s)| {
            d.schedule
                .s(d.schedule.entries[s.entry].station)
                .to_string()
        },
    )
}

/// `●` on air, `?` maybe, blank off.
pub fn air_glyph(a: OnAir) -> char {
    match a {
        OnAir::Yes => '●',
        OnAir::Maybe => '?',
        OnAir::No => ' ',
    }
}

/// A distance as `4423km` (empty without one).
pub fn km_label(km: Option<f64>) -> String {
    km.map_or_else(String::new, |k| format!("{:.0}km", k))
}

pub fn button_label(m: &StationsModule, b: StationsButton) -> String {
    let check = |on: bool, label: &str| format!("[{}] {label}", if on { 'x' } else { ' ' });
    match b {
        StationsButton::Lookup => check(m.cfg.lookup, "Lookup"),
        StationsButton::Manager => "[Manager]".into(),
        StationsButton::Update if m.is_updating() => "[Updating]".into(),
        StationsButton::Update => "[Update]".into(),
        StationsButton::OnStrip => check(m.cfg.on_strip, "On strip"),
        StationsButton::NoNavigate => check(m.cfg.no_navigate, "Don't navigate"),
    }
}

/// The checkboxes' row in `w` columns: `[ ] On strip [ ] Don't navigate`,
/// the second label shortened in a narrow panel.
fn checks_labels(m: &StationsModule, w: usize) -> [String; 2] {
    let strip = button_label(m, StationsButton::OnStrip);
    let mut nav = button_label(m, StationsButton::NoNavigate);
    for short in ["No navigate", "No nav"] {
        if strip.chars().count() + 1 + nav.chars().count() <= w {
            break;
        }
        nav = format!("{} {short}", &nav[..3]);
    }
    [strip, nav]
}

/// One list row, `w` columns: the on-air mark, (searching) the frequency,
/// the station, the distance on the right.
pub fn row_text(m: &StationsModule, s: &Shown, w: usize) -> String {
    let Some(d) = &m.data else {
        return String::new();
    };
    let e = &d.schedule.entries[s.entry];
    let km = km_label(s.km);
    let freq = if m.searching() || m.at_khz().is_some_and(|k| (k - e.khz).abs() >= 0.5) {
        format!("{} ", khz_label((e.khz * 1000.0).round() as u64))
    } else {
        String::new()
    };
    let left = format!("{}{freq}{}", air_glyph(s.air), d.schedule.s(e.station));
    let room = w.saturating_sub(km.chars().count() + 1);
    let left: String = left.chars().take(room).collect();
    let pad = w.saturating_sub(left.chars().count() + km.chars().count());
    format!("{left}{}{km}", " ".repeat(pad))
}

/// The selected station's languages, times and targets.
pub fn detail_text(m: &StationsModule) -> String {
    let (Some(d), Some(i)) = (&m.data, m.selected()) else {
        return String::new();
    };
    let s = &d.schedule;
    let e = &s.entries[i];
    format!("{} {} {}", s.languages(e), s.times(e), s.targets(e))
        .trim()
        .to_string()
}

pub fn render_stations_contents(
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
    let m = &state.stations;
    let w = inner.width as usize;
    let field = m.field();
    let mut rows: Vec<Vec<Tagged>> = Vec::new();

    // `[x] Lookup [Manager] [Update]`
    let mut r: Vec<Tagged> = Vec::new();
    for (i, b) in StationsButton::FIRST.iter().enumerate() {
        if i > 0 {
            r.push((Span::raw(" "), None));
        }
        let sel = focused && field == StationsField::Buttons && m.button() == *b;
        r.push((
            Span::styled(button_label(m, *b), theme.field_style(sel, false)),
            Some(HitTarget::StationsButton(*b)),
        ));
    }
    rows.push(r);

    // `[ ] On strip [ ] Don't navigate` (0.5.11)
    let mut r: Vec<Tagged> = Vec::new();
    for (i, (b, label)) in StationsButton::CHECKS
        .iter()
        .zip(checks_labels(m, w))
        .enumerate()
    {
        if i > 0 {
            r.push((Span::raw(" "), None));
        }
        let sel = focused && field == StationsField::Checks && m.button() == *b;
        r.push((
            Span::styled(label, theme.field_style(sel, false)),
            Some(HitTarget::StationsButton(*b)),
        ));
    }
    rows.push(r);

    // Find
    let editing = m.is_filter_editing();
    let find_style = theme.field_style(focused && field == StationsField::Find, editing);
    let find_target = Some(HitTarget::StationsField(StationsField::Find));
    // empty: a hint; typed or typing: `/` and the text over the whole row
    let r: Vec<Tagged> = if !editing && m.filter.is_empty() {
        vec![(
            Span::styled(
                "Find(/): name, kHz, language…"
                    .chars()
                    .take(w)
                    .collect::<String>(),
                find_style,
            ),
            find_target,
        )]
    } else {
        let mut r = vec![(Span::styled("/", find_style), find_target)];
        r.extend(
            text_spans(&m.filter, w.saturating_sub(1), find_style, editing)
                .into_iter()
                .map(|s| (s, find_target)),
        );
        r
    };
    rows.push(r);

    // The list's heading.
    let heading = if !m.cfg.on || m.data.is_none() {
        String::new()
    } else if m.searching() {
        format!("Found {}:", m.shown().len())
    } else if !m.cfg.lookup {
        "Lookup off".to_string()
    } else {
        match m.at_khz() {
            Some(k) if m.shown().is_empty() => {
                format!("None at {} kHz", khz_label((k * 1000.0).round() as u64))
            }
            Some(k) => format!("At {} kHz:", khz_label((k * 1000.0).round() as u64)),
            None => String::new(),
        }
    };
    rows.push(vec![(Span::styled(heading, theme.dim_style()), None)]);

    // The list.
    for k in 0..LIST_ROWS {
        let pos = m.scroll() + k;
        let Some(s) = m.shown().get(pos) else {
            rows.push(Vec::new());
            continue;
        };
        let mut st = Style::default().fg(if s.air == OnAir::No {
            theme.dim
        } else {
            theme.text
        });
        if pos == m.cursor() && focused && field == StationsField::Items {
            st = st.add_modifier(Modifier::REVERSED);
        }
        rows.push(vec![(
            Span::styled(row_text(m, s, w), st),
            Some(HitTarget::StationsRow(pos)),
        )]);
    }

    rows.push(vec![(
        Span::styled(detail_text(m), theme.dim_style()),
        None,
    )]);
    rows.push(vec![(
        Span::styled(m.status(crate::stations_app::today()), theme.dim_style()),
        None,
    )]);

    for (y, row) in rows.iter().enumerate() {
        if y as u16 >= inner.height {
            break;
        }
        let yy = inner.y + y as u16;
        if let Some((_, Some(t @ (HitTarget::StationsRow(_) | HitTarget::StationsField(_))))) =
            row.first()
        {
            hits.push(Rect::new(inner.x, yy, inner.width, 1), *t);
        }
        record_spans(hits, inner.x, yy, inner.width, row);
        buf.set_line(inner.x, yy, &untag(row), inner.width);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_put_the_distance_on_the_right() {
        let mut state = crate::stations_app::tests::with_stations();
        state.location = Some((54.84, 23.83));
        state.utc = crate::bookmarks::model::UtcNow {
            hhmm: 300,
            weekday: 5,
        };
        state.tune_active_to(765_000);
        state.sync_stations(false);
        let m = &state.stations;
        let line = row_text(m, &m.shown()[0], 30);
        assert_eq!(line.chars().count(), 30);
        assert!(line.starts_with("●CNR5 Cross-Strait"), "{line}");
        assert!(line.ends_with("km"), "{line}");
        let area = Rect::new(0, 0, 32, 2 + crate::eibi::module::MODULE_ROWS);
        let mut buf = Buffer::empty(area);
        let mut hits = HitMap::default();
        render_stations_contents(&mut buf, area, &state, true, &state.theme(), &mut hits);
        let text =
            |y: u16| -> String { (0..32).map(|x| buf[(x, y)].symbol().to_string()).collect() };
        assert!(
            text(1).contains("[x] Lookup [Manager] [Update]"),
            "{}",
            text(1)
        );
        // 30 columns: the second label shortened
        assert!(
            text(2).contains("[ ] On strip [ ] No navigate"),
            "{}",
            text(2)
        );
        assert!(text(4).contains("At 765 kHz:"), "{}", text(4));
        assert!(text(5).contains("CNR5"), "{}", text(5));
        assert!(text(10).contains("M 0000-1705 TWN"), "{}", text(10));
    }
}
