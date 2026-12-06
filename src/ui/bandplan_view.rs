//! The Bandplan module and the bandplan row of the spectrum (0.4.9, spec 29).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::Span;
use ratatui::widgets::{Block, Borders};

use crate::app::AppState;
use crate::bandplan::{BandPlan, BandplanField, Slot};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::render::{Tagged, record_spans, untag};
use crate::ui::theme::{BandColors, Theme};

/// The folded module's summary: the plan, or Off.
pub fn folded_summary(state: &AppState) -> String {
    match state.bandplan.shown() {
        Some(p) => p.name.clone(),
        None => "Off".to_string(),
    }
}

/// Render the Bandplan module body inside the module block at `area`:
/// `Show:[On]`, `Plan:[Mixed]`, `Colors:[System]` and the plan's band count
/// and country.
pub fn render_bandplan_contents(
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
    let m = &state.bandplan;
    let value = |f: BandplanField| match f {
        BandplanField::Show => (if m.on { "On" } else { "Off" }).to_string(),
        BandplanField::Plan => m.current().map_or("-".to_string(), |p| p.name.clone()),
        BandplanField::Colors => state.themes.bandplan_label().to_string(),
    };
    let label = |f: BandplanField| match f {
        BandplanField::Show => "Show:   ",
        BandplanField::Plan => "Plan:   ",
        BandplanField::Colors => "Colors: ",
    };
    let mut rows: Vec<Vec<Tagged>> = BandplanField::ALL
        .iter()
        .map(|&f| {
            let style = theme.field_style(focused && m.field == f, false);
            vec![(
                Span::styled(format!("{}[{}]", label(f), value(f)), style),
                Some(HitTarget::Bandplan(f)),
            )]
        })
        .collect();
    rows.push(vec![(Span::styled(m.info(), theme.dim_style()), None)]);
    for (y, row) in rows.iter().enumerate() {
        if y as u16 >= inner.height {
            break;
        }
        let yy = inner.y + y as u16;
        record_spans(hits, inner.x, yy, inner.width, row);
        buf.set_line(inner.x, yy, &untag(row), inner.width);
    }
}

/// Draw `plan`'s bands on the one-row `area` (the plot columns) showing
/// `center_hz +/- span_hz/2`: each band's fill, its edges in the type's
/// color, the names in the text color (see `bandplan::layout_row`).
pub fn render_bandplan_row(
    buf: &mut Buffer,
    area: Rect,
    plan: &BandPlan,
    center_hz: f64,
    span_hz: f64,
    colors: &BandColors,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let row = crate::bandplan::layout_row(plan, center_hz, span_hz, area.width as usize);
    let kind = |i: usize| colors.of(&plan.bands[i].kind);
    for (x, slot) in row.into_iter().enumerate() {
        let (symbol, style) = match slot {
            Slot::Empty => continue,
            Slot::Fill(i) => (" ".to_string(), Style::default().bg(kind(i).0)),
            Slot::Start(i) => {
                let (fill, edge) = kind(i);
                ("▏".to_string(), Style::default().fg(edge).bg(fill))
            }
            Slot::End(i) => {
                let (fill, edge) = kind(i);
                ("▕".to_string(), Style::default().fg(edge).bg(fill))
            }
            Slot::Text(i, c) => (
                c.to_string(),
                Style::default().fg(colors.text).bg(kind(i).0),
            ),
        };
        if let Some(cell) = buf.cell_mut((area.x + x as u16, area.y)) {
            cell.set_symbol(&symbol).set_style(style);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Color;

    #[test]
    fn the_row_paints_fill_edges_and_names_in_theme_colors() {
        let plan = BandPlan::embedded();
        let colors = Theme::builtin_retro().bandplan;
        // 7.0..7.2 MHz is the 40m ham band in the Mixed plan.
        let area = Rect::new(0, 0, 61, 1);
        let mut buf = Buffer::empty(area);
        render_bandplan_row(&mut buf, area, &plan, 7.1e6, 0.3e6, &colors);
        let text: String = (0..61).map(|x| buf[(x, 0)].symbol().to_string()).collect();
        assert!(text.contains("40m"), "{text}");
        let x = text.chars().position(|c| c == '4').unwrap() as u16;
        let (fill, _) = colors.of("amateur");
        assert_eq!(buf[(x, 0)].bg, fill);
        assert_eq!(buf[(x, 0)].fg, colors.text);
        assert!(text.contains('▏') && text.contains('▕'), "{text}");
        assert_ne!(fill, Color::Reset);
    }

    #[test]
    fn the_module_lists_its_controls() {
        let state = AppState::default();
        let area = Rect::new(0, 0, 32, 2 + crate::bandplan::MODULE_ROWS);
        let mut buf = Buffer::empty(area);
        let mut hits = HitMap::default();
        render_bandplan_contents(&mut buf, area, &state, true, &state.theme(), &mut hits);
        let line =
            |y: u16| -> String { (0..32).map(|x| buf[(x, y)].symbol().to_string()).collect() };
        assert!(line(1).contains("Show:   [On]"));
        assert!(line(2).contains("Plan:   [Mixed]"));
        assert!(line(3).contains("Colors: [System]"));
        assert!(line(4).contains("bands, Worldwide"), "{}", line(4));
    }
}
