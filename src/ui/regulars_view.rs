//! The Regulars list and detail (SPECIFICATION.md 61), shared by the message
//! views: who is heard again and again, sorted by the days heard.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};

use crate::dsc::time::TimeZone;
pub use crate::regulars::{counted, detail_fields};
use crate::regulars::{Regular, RegularsBook, day_bar, last_heard_text};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::theme::Theme;

/// What a service puts in the list.
pub struct Columns<'a> {
    /// The identity's heading (`MMSI`) and width.
    pub id_head: &'a str,
    pub id_w: usize,
    /// What the identities are, for the title (`ships`).
    pub what: &'a str,
    /// Who an identity is (a name, a country).
    pub who: &'a dyn Fn(&Regular) -> String,
    /// Whether an identity is watched (marked `★`).
    pub watched: &'a dyn Fn(&Regular) -> bool,
    /// The keys of the hint line at the bottom.
    pub hint: &'a str,
}

/// `s` cut or padded to exactly `w` columns.
fn cell(s: &str, w: usize) -> String {
    let mut out: String = s.chars().take(w).collect();
    let n = out.chars().count();
    out.extend(std::iter::repeat_n(' ', w - n));
    out
}

/// Column widths for `w` columns: (id, who, days, count, last, bar, km);
/// zero = not shown. The bar and the km go first when narrow.
fn widths(w: usize, id_w: usize) -> [usize; 7] {
    let mut c = [id_w + 2, 0, 9, 5, 12, 14, 6];
    let used = |c: &[usize; 7]| c.iter().filter(|x| **x > 0).map(|x| x + 1).sum::<usize>();
    for drop in [5, 6] {
        if used(&c) + 10 > w {
            c[drop] = 0;
        }
    }
    c[1] = w.saturating_sub(used(&c) + 1).max(4);
    c
}

/// The title of the list.
pub fn title(book: &RegularsBook, what: &str, sel: Option<usize>) -> String {
    let what = match what.strip_suffix('s') {
        Some(one) if book.total() == 1 => one,
        _ => what,
    };
    let mut t = format!(
        " Regulars: {} {what} in {} days  sort: {}",
        book.total(),
        book.days,
        book.sort.name()
    );
    if book.show != crate::regulars::Show::All {
        t.push_str(&format!("  [{}]", book.show.name()));
    }
    if !book.query().is_empty() {
        t.push_str(&format!("  [/{}]", book.query()));
    }
    if !book.is_empty() {
        t.push_str(&format!("  {} of {}", sel.map_or(0, |s| s + 1), book.len()));
    }
    if let Some((d, n)) = book.progress() {
        t.push_str(&format!("  counting {d} of {n} days..."));
    }
    t.push(' ');
    t
}

/// Draw the list into `r`; rows from `top`. `row_hit` is the hit target of a
/// row (its index in the list).
#[allow(clippy::too_many_arguments)]
pub fn render_list(
    frame: &mut Frame,
    r: Rect,
    book: &RegularsBook,
    cols: &Columns,
    tz: &TimeZone,
    top: usize,
    focused: bool,
    theme: &Theme,
    hits: &mut HitMap,
    list_hit: HitTarget,
    row_hit: fn(usize) -> HitTarget,
) {
    if r.height < 3 {
        return;
    }
    let sel = book.selected_row();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(title(book, cols.what, sel))
        .title_bottom(Line::from(Span::styled(cols.hint, theme.dim_style())));
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(inner, list_hit);
    let w = inner.width as usize;
    let c = widths(w, cols.id_w);
    let join = |cells: [String; 7]| {
        cells
            .iter()
            .zip(c)
            .filter(|(_, w)| *w > 0)
            .map(|(s, w)| cell(s, w))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let days_head = format!("DAYS 7/{}", book.days.min(999));
    let mut lines = vec![Line::from(Span::styled(
        cell(
            &join([
                format!("  {}", cols.id_head),
                "NAME / WHO".into(),
                format!("{days_head:>9}"),
                "COUNT".into(),
                "LAST".into(),
                "LAST 14 DAYS".into(),
                "    KM".into(),
            ]),
            w,
        ),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    ))];
    let rows = r.height.saturating_sub(3) as usize;
    let n = book.len();
    let top = top.min(n.saturating_sub(rows));
    for i in top..(top + rows).min(n) {
        let Some(g) = book.row(i) else { break };
        let km = g
            .km_from(book.home())
            .map_or_else(String::new, |k| format!("{k:.0}"));
        let text = cell(
            &join([
                format!("{}{}", if (cols.watched)(g) { "★ " } else { "  " }, g.id()),
                (cols.who)(g),
                format!("{:>4} {:>4}", g.days_of_last(7), g.days_heard()),
                format!("{:>5}", g.count),
                last_heard_text(g, tz),
                day_bar(&g.per_day, 14),
                format!("{km:>6}"),
            ]),
            w,
        );
        let mut style = if g.days_of_last(7) == 0 {
            theme.dim_style()
        } else {
            theme.text_style()
        };
        if Some(i) == sel {
            style = if focused {
                Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
            } else {
                style.add_modifier(Modifier::REVERSED)
            };
        }
        hits.push(
            Rect::new(inner.x, inner.y + 1 + (i - top) as u16, inner.width, 1),
            row_hit(i),
        );
        lines.push(Line::from(Span::styled(text, style)));
    }
    if n == 0 {
        let why = if book.progress().is_some() || !book.counted() {
            "(counting the days...)"
        } else if book.total() > 0 {
            "(none passes the filters: Esc clears them)"
        } else {
            "(nobody heard in these days yet)"
        };
        lines.push(Line::from(Span::styled(why, theme.dim_style())));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_lists_drop_the_bar_then_the_km() {
        let wide = widths(100, 9);
        assert!(wide[5] > 0 && wide[6] > 0 && wide[1] >= 10);
        let mid = widths(60, 9);
        assert_eq!(mid[5], 0, "no bar");
        let narrow = widths(46, 9);
        assert_eq!((narrow[5], narrow[6]), (0, 0));
        assert!(narrow[1] >= 4);
    }
}
