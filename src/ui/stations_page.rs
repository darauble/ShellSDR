//! The Stations page in the Work Area (spec 54.4): the settings row, Find,
//! a table of every station (or the found ones, or those on air), the
//! selected station's slots spelled out with their sites and distances,
//! the function keys.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Widget};

use crate::app::AppState;
use crate::eibi::OnAir;
use crate::eibi::module::{PAGE_BUTTONS, PageFind};
use crate::ui::bookmark_view::{khz_label, text_spans};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::nav::Focus;
use crate::ui::render::{Tagged, record_spans, untag};
use crate::ui::stations_view::{air_glyph, km_label};
use crate::ui::theme::Theme;

pub const FKEYS: [(u8, &str); 9] = [
    (1, "Help"),
    (2, "±5kHz"),
    (3, "File"),
    (4, "Copy"),
    (5, "Update"),
    (6, "Tune"),
    (7, "Find"),
    (8, "Now"),
    (9, "UTC/Local"),
];

fn cut(s: &str, w: usize) -> String {
    let t: String = s.chars().take(w).collect();
    format!("{t:<w$}")
}

/// The table and the selected station's details: beside each other on a
/// wide page, the details below on a tall one (as in NAVTEX and DSC).
pub fn split(body: Rect) -> (Rect, Rect) {
    if body.width as f32 > 2.2 * body.height as f32 {
        let lw = body.width * 3 / 5;
        (
            Rect::new(body.x, body.y, lw, body.height),
            Rect::new(body.x + lw, body.y, body.width - lw, body.height),
        )
    } else {
        let lh = body.height * 3 / 5;
        (
            Rect::new(body.x, body.y, body.width, lh),
            Rect::new(body.x, body.y + lh, body.width, body.height - lh),
        )
    }
}

pub fn render_stations_page(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    if area.height < 6 {
        return;
    }
    let fkeys = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    crate::ui::page::render_fkey_bar(frame, fkeys, &FKEYS, theme, hits);
    let m = &state.stations;
    let focused = state.nav.focus == Focus::WorkArea;
    let w = area.width as usize;
    let buf = frame.buffer_mut();
    let line_at = |buf: &mut ratatui::buffer::Buffer, hits: &mut HitMap, y: u16, row: &[Tagged]| {
        record_spans(hits, area.x, y, area.width, row);
        buf.set_line(area.x, y, &untag(row), area.width);
    };

    // The settings row: `[File…]  [Update]  [x] Lookup  [x] On strip
    // [ ] Don't navigate  Time: [UTC]`.
    let checks = [m.cfg.lookup, m.cfg.on_strip];
    let mut r: Vec<Tagged> = Vec::new();
    for (i, label) in PAGE_BUTTONS.iter().enumerate() {
        if i > 0 {
            r.push((Span::raw("  "), None));
        }
        let text = match i {
            1 if m.is_updating() => "[Updating]".to_string(),
            2 | 3 => format!("[{}] {label}", if checks[i - 2] { 'x' } else { ' ' }),
            4 => format!("Time: [{}]", if m.cfg.local_time { "Local" } else { "UTC" }),
            _ => label.to_string(),
        };
        r.push((
            Span::styled(text, theme.field_style(false, false)),
            Some(HitTarget::StationsPageButton(i as u8)),
        ));
        if i == 3 {
            let nav = if m.cfg.no_navigate { 'x' } else { ' ' };
            r.push((Span::raw("  "), None));
            r.push((
                Span::styled(
                    format!("[{nav}] Don't navigate"),
                    theme.field_style(false, false),
                ),
                Some(HitTarget::StationsPageButton(
                    crate::eibi::module::PAGE_NO_NAVIGATE,
                )),
            ));
        }
    }
    line_at(buf, hits, area.y, &r);

    // The filters: `Name: [...]  Language: [...]  On air at: [now ] [Now]`.
    let p = &m.page;
    let lang_w = 14usize;
    let time_w = 4usize;
    let fixed = 7 + 1 + 13 + lang_w + 1 + 14 + time_w + 2 + 5;
    let name_w = w.saturating_sub(fixed).clamp(10, 40);
    let mut r: Vec<Tagged> = Vec::new();
    let field = |r: &mut Vec<Tagged>, label: &str, f: PageFind, width: usize, placeholder: &str| {
        let editing = p.editing == Some(f);
        let st = theme.field_style(editing, editing);
        let t = Some(HitTarget::StationsPageFind(f));
        r.push((Span::styled(format!("{label}["), theme.text_style()), t));
        let input = p.input(f);
        if !editing && input.is_empty() {
            r.push((
                Span::styled(format!("{placeholder:<width$}"), theme.dim_style()),
                t,
            ));
        } else {
            let spans = text_spans(input, width, st, editing);
            let used: usize = spans.iter().map(|s| s.content.chars().count()).sum();
            r.extend(spans.into_iter().map(|s| (s, t)));
            if used < width {
                r.push((Span::styled(" ".repeat(width - used), st), t));
            }
        }
        r.push((Span::styled("]", theme.text_style()), t));
    };
    field(&mut r, "Name: ", PageFind::Name, name_w, "");
    r.push((Span::raw("  "), None));
    field(&mut r, "Language: ", PageFind::Language, lang_w, "");
    r.push((Span::raw("  "), None));
    let any = if p.at_now { "now" } else { "any" };
    field(&mut r, "On air at: ", PageFind::Time, time_w, any);
    r.push((Span::raw(" "), None));
    r.push((
        Span::styled(
            if p.at_now { "[Any]" } else { "[Now]" },
            theme.field_style(false, false),
        ),
        Some(HitTarget::StationsPageButton(5)),
    ));
    line_at(buf, hits, area.y + 1, &r);

    // Under Name: `Freq: [9410 ] kHz  [ ] ±5 kHz` (0.5.11); every filter
    // set applies at once.
    let mut r: Vec<Tagged> = Vec::new();
    field(&mut r, "Freq: ", PageFind::Freq, 6, "any");
    r.push((Span::styled(" kHz  ", theme.text_style()), None));
    r.push((
        Span::styled(
            format!("[{}] ±5 kHz", if p.freq_wide { 'x' } else { ' ' }),
            theme.field_style(false, false),
        ),
        Some(HitTarget::StationsPageButton(
            crate::eibi::module::PAGE_FREQ_WIDE,
        )),
    ));
    line_at(buf, hits, area.y + 2, &r);

    let body = Rect::new(
        area.x,
        area.y + 3,
        area.width,
        area.height.saturating_sub(4),
    );
    if body.height < 3 {
        return;
    }
    let (list_r, detail_r) = split(body);
    let status = m.status(crate::stations_app::today());
    let Some(d) = &m.data else {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(theme.border_style(focused))
            .title(format!(" Stations  {status} "));
        block.render(list_r, buf);
        return;
    };
    let s = &d.schedule;
    let now = state.utc;
    let list = m.page_list(now);
    let cursor = m.page.cursor.min(list.len().saturating_sub(1));

    // The table.
    let title = if list.is_empty() {
        format!(" Stations: 0  {status} ")
    } else {
        format!(" Stations: {} of {}  {status} ", cursor + 1, list.len())
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(title);
    let inner = block.inner(list_r);
    block.render(list_r, buf);
    let lw = inner.width as usize;
    let table_y = inner.y + 1;
    let table_h = inner.height.saturating_sub(1) as usize;
    // columns: mark, kHz, station, ITU, languages, targets, times, km
    let (kw, sw, iw, lw2, tw, mw) = (8usize, 24usize, 4usize, 10usize, 9usize, 6usize);
    let times_w = lw
        .saturating_sub(1 + kw + sw + iw + lw2 + tw + mw + 6)
        .max(8);
    let head = format!(
        " {:>kw$} {} {} {} {} {} {:>mw$}",
        "kHz",
        cut("Station", sw),
        cut("ITU", iw),
        cut("Lang", lw2),
        cut("Target", tw),
        cut("Times", times_w),
        "km"
    )
    .replacen("Times", if m.cfg.local_time { "Local" } else { "UTC  " }, 1);
    buf.set_line(
        inner.x,
        inner.y,
        &Line::from(Span::styled(
            head,
            theme.dim_style().add_modifier(Modifier::BOLD),
        )),
        inner.width,
    );
    let mut scroll = m.page.scroll.get();
    if cursor < scroll {
        scroll = cursor;
    } else if table_h > 0 && cursor >= scroll + table_h {
        scroll = cursor + 1 - table_h;
    }
    // no empty rows under the last station
    scroll = scroll.min(list.len().saturating_sub(table_h));
    m.page.scroll.set(scroll);
    for k in 0..table_h {
        let pos = scroll + k;
        let Some(&i) = list.get(pos) else {
            break;
        };
        let e = &s.entries[i];
        let air = s.on_air(e, now);
        let km = match (&d.readme, state.location) {
            (Some(r), Some(loc)) => s.distance_km(e, r, loc, now),
            _ => None,
        };
        let text = format!(
            "{}{:>kw$} {} {} {} {} {} {:>mw$}",
            air_glyph(air),
            khz_label((e.khz * 1000.0).round() as u64),
            cut(s.s(e.station), sw),
            cut(s.s(e.itu), iw),
            cut(&s.languages(e), lw2),
            cut(&s.targets(e), tw),
            cut(&s.times_at(e, m.shown_offset()), times_w),
            km_label(km).trim_end_matches("km"),
        );
        let mut st = Style::default().fg(if air == OnAir::No {
            theme.dim
        } else {
            theme.text
        });
        if pos == cursor {
            st = st.add_modifier(Modifier::REVERSED);
            if !focused {
                st = st.add_modifier(Modifier::DIM);
            }
        }
        let y = table_y + k as u16;
        buf.set_line(inner.x, y, &Line::from(Span::styled(text, st)), inner.width);
        hits.push(
            Rect::new(inner.x, y, inner.width, 1),
            HitTarget::StationsPageRow(pos),
        );
    }
    if list.is_empty() && table_h > 0 {
        let note = if m.searching() {
            "(no match)"
        } else {
            "(none)"
        };
        buf.set_string(inner.x + 1, table_y, note, theme.dim_style());
    }

    // The selected station's details.
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(false))
        .title(" Station ");
    let inner = block.inner(detail_r);
    block.render(detail_r, buf);
    let Some(&i) = list.get(cursor) else {
        return;
    };
    let details = crate::eibi::details::details(
        s,
        &s.entries[i],
        d.readme.as_ref(),
        state.location,
        now,
        state.utc_offset_min,
    );
    let all = crate::eibi::details::lines(&details, inner.width as usize);
    let rows = inner.height as usize;
    for (k, (l, _)) in all.iter().take(rows).enumerate() {
        // the name stands out
        let style = if k == 0 {
            theme.text_style().add_modifier(Modifier::BOLD)
        } else {
            theme.text_style()
        };
        buf.set_line(
            inner.x,
            inner.y + k as u16,
            &Line::from(Span::styled(l.clone(), style)),
            inner.width,
        );
    }
    if all.len() > rows && rows > 0 {
        let more = format!("… {} more lines", all.len() - rows + 1);
        buf.set_line(
            inner.x,
            inner.y + rows as u16 - 1,
            &Line::from(Span::styled(more, theme.dim_style())),
            inner.width,
        );
    }
}
