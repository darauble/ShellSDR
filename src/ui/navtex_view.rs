//! The NAVTEX Work Area view (0.4.13, spec 34.6): a menu bar (F9), the
//! status line, the live text, the alert banner, the list with the detail
//! beside or below it, and the function-key bar.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::{AppState, RunState};
use crate::navtex::frame::Kind;
use crate::navtex::record;
use crate::navtex::service::{NavtexService, first_line};
use crate::navtex_app::{FKEYS, MENUS, NavtexCmd, NavtexPart};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::nav::Focus;
use crate::ui::theme::Theme;

/// Rows of live text (inside its border).
const LIVE_ROWS: u16 = 4;

/// The view's regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct NavtexLayout {
    pub menu: Rect,
    pub status: Rect,
    pub live: Rect,
    pub banner: Rect,
    pub list: Rect,
    pub detail: Rect,
    pub fkeys: Rect,
}

impl NavtexLayout {
    /// Rows the list shows (inside its border, below its header).
    pub fn list_rows(&self) -> usize {
        self.list.height.saturating_sub(3) as usize
    }

    pub fn detail_rows(&self) -> usize {
        self.detail.height.saturating_sub(2) as usize
    }
}

/// Lay out the view in `area`.
pub fn layout(area: Rect, detail_open: bool, banner: bool, live: bool) -> NavtexLayout {
    let row = |y: u16, h: u16| Rect::new(area.x, y, area.width, h);
    let bottom = area.y + area.height;
    let menu = row(area.y, 1.min(area.height));
    let fkeys = if area.height >= 2 {
        row(bottom - 1, 1)
    } else {
        Rect::default()
    };
    let mut y = menu.y + menu.height;
    let end = fkeys.y.max(y);
    let take = |y: &mut u16, h: u16| {
        let h = h.min(end.saturating_sub(*y));
        let r = row(*y, h);
        *y += h;
        r
    };
    let status = take(&mut y, 1);
    // small screens give the live text up first
    let live = if live && area.height >= 16 {
        take(&mut y, LIVE_ROWS + 2)
    } else {
        Rect::default()
    };
    let banner = if banner {
        take(&mut y, 1)
    } else {
        Rect::default()
    };
    let rest = end.saturating_sub(y);
    let body = take(&mut y, rest);
    let (list, detail) = if !detail_open || body.is_empty() {
        (body, Rect::default())
    } else if body.width as f32 > 2.2 * body.height as f32 {
        let lw = body.width / 2;
        (
            Rect::new(body.x, body.y, lw, body.height),
            Rect::new(body.x + lw, body.y, body.width - lw, body.height),
        )
    } else {
        let lh = body.height * 2 / 5;
        (
            Rect::new(body.x, body.y, body.width, lh),
            Rect::new(body.x, body.y + lh, body.width, body.height - lh),
        )
    };
    NavtexLayout {
        menu,
        status,
        live,
        banner,
        list,
        detail,
        fkeys,
    }
}

/// The layout for the current state.
pub fn layout_for(area: Rect, state: &AppState) -> NavtexLayout {
    let banner = state.navtex.as_ref().is_some_and(|s| s.alert().is_some());
    layout(
        area,
        state.navtex_ui.detail_open,
        banner,
        state.navtex_ui.live_open,
    )
}

/// Cut `text` into lines of at most `width` characters, keeping its own
/// line breaks (the text as sent is not reflowed).
fn hard_wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(8);
    let mut out = Vec::new();
    for line in text.split('\n') {
        let chars: Vec<char> = line.chars().collect();
        if chars.is_empty() {
            out.push(String::new());
            continue;
        }
        for piece in chars.chunks(width) {
            out.push(piece.iter().collect());
        }
    }
    out
}

/// The detail's lines at `width`: (text, is a header line).
pub fn detail_lines(state: &AppState, width: usize) -> Vec<(String, bool)> {
    let Some(svc) = state.navtex.as_ref() else {
        return Vec::new();
    };
    if state.navtex_ui.regulars {
        let Some(fields) = crate::navtex_app::regular_detail_fields(svc) else {
            return Vec::new();
        };
        let label_w = fields
            .iter()
            .map(|(l, _)| l.chars().count())
            .max()
            .unwrap_or(0);
        return fields
            .iter()
            .flat_map(|(l, v)| hard_wrap(&format!("{l:label_w$} : {v}"), width))
            .map(|x| (x, false))
            .collect();
    }
    let (Some(fields), Some(e)) = (svc.detail_fields(), svc.selected_entry()) else {
        return Vec::new();
    };
    let label_w = fields
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    for (l, v) in &fields {
        for x in hard_wrap(&format!("{l:label_w$} : {v}"), width) {
            out.push((x, true));
        }
    }
    out.push((String::new(), false));
    let text = e.rec.text.trim_end_matches('\n');
    for x in hard_wrap(text, width) {
        out.push((x, false));
    }
    out
}

/// `s` cut or padded to exactly `w` columns.
fn cell(s: &str, w: usize) -> String {
    let mut out: String = s.chars().take(w).collect();
    let n = out.chars().count();
    out.extend(std::iter::repeat_n(' ', w - n));
    out
}

fn header_style(theme: &Theme) -> Style {
    Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD)
}

fn selected_style(theme: &Theme, focused: bool, base: Style) -> Style {
    if focused {
        Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
    } else {
        base.add_modifier(Modifier::REVERSED)
    }
}

fn record_style(r: &record::Record, theme: &Theme) -> Style {
    if r.kind == Kind::Message && record::is_sar(r.b2) {
        Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
    } else if r.kind == Kind::Message && record::is_safety(r.b2) {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else if r.kind == Kind::Message && !r.complete {
        theme.dim_style()
    } else {
        theme.text_style()
    }
}

/// Draw the NAVTEX view into `area`.
pub fn render_navtex_view(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    hits.push(area, HitTarget::NavtexView);
    let Some(svc) = state.navtex.as_ref() else {
        return;
    };
    let l = layout_for(area, state);
    render_menu_bar(frame, l.menu, state, theme, hits);
    render_status(frame, l.status, state, svc, theme);
    render_live(frame, l.live, state, svc, theme);
    if let Some(a) = svc.alert() {
        let text = format!(" {}  [a: acknowledge] ", a.summary);
        frame.render_widget(
            Paragraph::new(cell(&text, l.banner.width as usize)).style(
                Style::default()
                    .fg(Color::White)
                    .bg(Color::Red)
                    .add_modifier(Modifier::BOLD),
            ),
            l.banner,
        );
        hits.push(l.banner, HitTarget::NavtexBanner);
    }
    if state.navtex_ui.regulars {
        let cols = crate::ui::regulars_view::Columns {
            id_head: "ID/KHZ",
            id_w: 8,
            what: "stations",
            who: &crate::navtex_app::regular_who,
            watched: &|_| false,
            hint: " Enter: their messages  s: sort  n: new/gone  p: period  g: messages ",
        };
        let focused =
            state.nav.focus == Focus::WorkArea && state.navtex_ui.part == NavtexPart::List;
        crate::ui::regulars_view::render_list(
            frame,
            l.list,
            svc.regulars(),
            &cols,
            svc.tz(),
            state.navtex_ui.reg_top,
            focused,
            theme,
            hits,
            HitTarget::NavtexList,
            HitTarget::NavtexRow,
        );
    } else {
        render_list(frame, l.list, state, svc, theme, hits);
    }
    if !l.detail.is_empty() {
        render_detail(frame, l.detail, state, theme, hits);
    }
    render_fkeys(frame, l.fkeys, state, theme, hits);
    if let Some((top, item)) = state.navtex_ui.menu {
        render_menu(frame, area, l.menu, top, item, state, theme, hits);
    }
}

fn render_menu_bar(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    if r.is_empty() {
        return;
    }
    let mut spans = Vec::new();
    let mut x = r.x;
    for (i, (title, _)) in MENUS.iter().enumerate() {
        let t = format!(" {title} ");
        let w = t.chars().count() as u16;
        let open = state.navtex_ui.menu.is_some_and(|(top, _)| top == i);
        let style = if open {
            Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
        } else {
            theme.text_style()
        };
        hits.push(
            Rect::new(x, r.y, w.min((r.x + r.width).saturating_sub(x)), 1),
            HitTarget::NavtexMenuTitle(i),
        );
        spans.push(Span::styled(t, style));
        x += w;
        if x >= r.x + r.width {
            break;
        }
    }
    let used = (x - r.x) as usize;
    let right = match &state.navtex_ui.notice {
        Some((n, _)) => n.clone(),
        None => "F9 menu".to_string(),
    };
    let room = (r.width as usize).saturating_sub(used + 1);
    let right: String = right.chars().take(room).collect();
    let pad = (r.width as usize).saturating_sub(used + right.chars().count());
    spans.push(Span::raw(" ".repeat(pad)));
    let style = if state.navtex_ui.notice.is_some() {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        theme.dim_style()
    };
    spans.push(Span::styled(right, style));
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

fn render_status(frame: &mut Frame, r: Rect, state: &AppState, svc: &NavtexService, theme: &Theme) {
    if r.is_empty() {
        return;
    }
    let live = state.run == RunState::Running;
    let (sync, afc) = svc.status_of(&state.radio.active().name);
    let mode = if !live {
        Span::styled(" Stopped ", theme.text_style().add_modifier(Modifier::BOLD))
    } else if sync {
        Span::styled(
            " IN PHASE ",
            Style::default()
                .fg(Color::Black)
                .bg(Color::Green)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" Hunting ", theme.text_style().add_modifier(Modifier::BOLD))
    };
    let p = svc.prefs();
    let mut flags = Vec::new();
    if p.safety_only {
        flags.push("safety only");
    }
    if p.sar_only {
        flags.push("SAR only");
    }
    if p.hide_text {
        flags.push("no free text");
    }
    if p.every_copy {
        flags.push("every copy");
    }
    let (day, today) = svc.day();
    let text = format!(
        " AFC {:+.0} Hz  {}: {} received, {} shown{}{}",
        afc,
        if today { "today" } else { day },
        svc.total(),
        svc.len(),
        if flags.is_empty() {
            String::new()
        } else {
            format!("  [{}]", flags.join(", "))
        },
        if state.navtex_ui.live_open {
            ""
        } else {
            "  (F3: live text)"
        }
    );
    let w = (r.width as usize).saturating_sub(mode.content.chars().count());
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            mode,
            Span::styled(cell(&text, w), theme.text_style()),
        ])),
        r,
    );
}

/// The active VFO's live text; its name and frequency in the title (two
/// NAVTEX VFOs share the list, not the live text; 0.5.14).
fn render_live(frame: &mut Frame, r: Rect, state: &AppState, svc: &NavtexService, theme: &Theme) {
    if r.height < 3 {
        return;
    }
    let v = state.radio.active();
    let whose = format!("{} {:.1} kHz", v.name, v.frequency_hz as f64 / 1000.0);
    let title = match svc.receiving_of(&v.name) {
        Some((id, _)) => format!(" Live: {whose}, receiving ZCZC {id} "),
        None => format!(" Live: {whose} "),
    };
    let text = svc.live_of(&v.name);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(false))
        .title(title);
    let inner = block.inner(r);
    frame.render_widget(block, r);
    if inner.is_empty() {
        return;
    }
    let lines = hard_wrap(text, inner.width as usize);
    // the newest lines, the last one maybe still growing
    let mut lines: Vec<&String> = lines.iter().collect();
    while lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let rows = inner.height as usize;
    let shown: Vec<Line> = lines
        .iter()
        .skip(lines.len().saturating_sub(rows))
        .map(|l| Line::from(Span::styled((*l).clone(), theme.text_style())))
        .collect();
    if shown.is_empty() || text.trim().is_empty() {
        frame.render_widget(
            Paragraph::new("(nothing received yet)").style(theme.dim_style()),
            inner,
        );
        return;
    }
    frame.render_widget(Paragraph::new(shown), inner);
}

/// Column widths: time, id, station, km, subject, lost, text.
fn columns(w: usize) -> [usize; 7] {
    let mut c = [5, 4, 16, 5, 22, 4, 0];
    let used = |c: &[usize; 7]| c.iter().filter(|x| **x > 0).map(|x| x + 1).sum::<usize>();
    if used(&c) + 10 > w {
        c[4] = 0;
    }
    if used(&c) + 10 > w {
        c[3] = 0;
    }
    let rest = w.saturating_sub(used(&c) + 1);
    if rest >= 6 {
        c[6] = rest;
    }
    c
}

fn render_list(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    svc: &NavtexService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    if r.height < 3 {
        return;
    }
    let focused = state.nav.focus == Focus::WorkArea && state.navtex_ui.part == NavtexPart::List;
    let n = svc.len();
    let sel = svc.selected_row();
    let (day, _) = svc.day();
    let mut title = format!(
        " Messages: {} of {n}  File: {day} ",
        sel.map_or(0, |s| s + 1)
    );
    if !svc.query().is_empty() {
        title.push_str(&format!("[/{}] ", svc.query()));
    }
    if !svc.follow() {
        title.push_str("[Hold] ");
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(title);
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(inner, HitTarget::NavtexList);
    let rows = inner.height.saturating_sub(1) as usize;
    let w = inner.width as usize;
    let c = columns(w);
    let join = |cells: [String; 7]| {
        cells
            .iter()
            .zip(c)
            .filter(|(_, w)| *w > 0)
            .map(|(s, w)| cell(s, w))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let heads = ["TIME", "ID", "STATION", "KM", "SUBJECT", "LOST", "TEXT"];
    let mut lines = vec![Line::from(Span::styled(
        cell(&join(heads.map(String::from)), w),
        header_style(theme),
    ))];
    let tz = crate::dsc_app::local_tz();
    let top = state.navtex_ui.list_top.min(n.saturating_sub(rows));
    for row in top..(top + rows).min(n) {
        let Some(e) = svc.row(row) else { break };
        let rec = &e.rec;
        let off = crate::dsc::time::offset_at(&tz, rec.utc);
        let (id, subject) = match rec.kind {
            Kind::Message => (rec.id.clone(), record::subject(rec.b2).to_string()),
            Kind::Text => (
                rec.de.clone().unwrap_or_else(|| "TEXT".into()),
                rec.title.clone().unwrap_or_else(|| "free text".into()),
            ),
        };
        let times = svc.row_index(row).map_or(1, |i| svc.received_times(i));
        let station = rec.st.as_ref().map_or_else(
            || rec.b1.map(|b| format!("({b})")).unwrap_or_default(),
            |s| s.name.clone(),
        );
        let km = rec
            .st
            .as_ref()
            .and_then(|s| s.km)
            .map(|k| format!("{k:.0}"))
            .unwrap_or_default();
        let mark = if rec.kind == Kind::Message && !rec.complete {
            "~"
        } else if times > 1 {
            "x"
        } else {
            ""
        };
        let text = cell(
            &join([
                crate::dsc::time::local_time(rec.utc, off),
                id,
                station,
                format!("{km:>5}"),
                subject,
                format!("{:>3.0}%", rec.lost_pct()),
                format!(
                    "{mark}{}{}",
                    if times > 1 {
                        times.to_string() + " "
                    } else {
                        String::new()
                    },
                    first_line(&rec.text)
                ),
            ]),
            w,
        );
        let mut style = record_style(rec, theme);
        if Some(row) == sel {
            style = selected_style(theme, focused, style);
        }
        hits.push(
            Rect::new(inner.x, inner.y + 1 + (row - top) as u16, inner.width, 1),
            HitTarget::NavtexRow(row),
        );
        lines.push(Line::from(Span::styled(text, style)));
    }
    if n == 0 {
        let why = if svc.total() > 0 {
            "(all messages filtered: Esc clears the filters)"
        } else {
            "(no messages on this day yet)"
        };
        lines.push(Line::from(Span::styled(why, theme.dim_style())));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_detail(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    let focused = state.nav.focus == Focus::WorkArea && state.navtex_ui.part == NavtexPart::Detail;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(if state.navtex_ui.regulars {
            " Regular details "
        } else {
            " Message "
        });
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(r, HitTarget::NavtexDetail);
    if inner.is_empty() {
        return;
    }
    let all = detail_lines(state, inner.width as usize);
    let rows = inner.height as usize;
    let top = state
        .navtex_ui
        .detail_scroll
        .min(all.len().saturating_sub(rows));
    let lines: Vec<Line> = all
        .iter()
        .skip(top)
        .take(rows)
        .map(|(l, head)| {
            let style = if *head {
                theme.dim_style()
            } else {
                theme.text_style()
            };
            Line::from(Span::styled(l.clone(), style))
        })
        .collect();
    if lines.is_empty() {
        frame.render_widget(
            Paragraph::new("(no message selected)").style(theme.dim_style()),
            inner,
        );
        return;
    }
    frame.render_widget(Paragraph::new(lines), inner);
    if all.len() > rows && r.width > 12 {
        let ind = format!(" {}/{} ", top + 1, all.len() - rows + 1);
        let x = r.x + r.width - 1 - ind.chars().count() as u16;
        frame.render_widget(
            Paragraph::new(ind).style(theme.dim_style()),
            Rect::new(x, r.y + r.height - 1, r.width - (x - r.x) - 1, 1),
        );
    }
}

fn fkey_text(cmd: NavtexCmd, state: &AppState) -> String {
    match cmd {
        NavtexCmd::Follow => {
            if state.navtex_toggle_state(NavtexCmd::Follow).unwrap_or(true) {
                "Follow".into()
            } else {
                "Hold".into()
            }
        }
        c => crate::navtex_app::fkey_label(c).into(),
    }
}

fn render_fkeys(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    if r.is_empty() {
        return;
    }
    let n = FKEYS.len() as u16;
    let cellw = (r.width / n).max(4);
    let mut spans = Vec::new();
    let label_style = Style::default().fg(theme.editing_fg).bg(theme.editing_bg);
    for (i, (k, cmd)) in FKEYS.iter().enumerate() {
        let x = r.x + i as u16 * cellw;
        if x >= r.x + r.width {
            break;
        }
        let w = if i as u16 == n - 1 {
            r.x + r.width - x
        } else {
            cellw.min(r.x + r.width - x)
        };
        let num = k.to_string();
        let room = (w as usize).saturating_sub(num.len());
        spans.push(Span::styled(
            num,
            theme.text_style().add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            cell(&fkey_text(*cmd, state), room),
            label_style,
        ));
        hits.push(Rect::new(x, r.y, w, 1), HitTarget::NavtexFKey(*k));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

#[allow(clippy::too_many_arguments)]
fn render_menu(
    frame: &mut Frame,
    area: Rect,
    bar: Rect,
    top: usize,
    item: usize,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let x0 = bar.x
        + MENUS[..top]
            .iter()
            .map(|(t, _)| t.chars().count() as u16 + 2)
            .sum::<u16>();
    let items = MENUS[top].1;
    let rows: Vec<String> = items
        .iter()
        .map(|it| {
            let state_txt = match state.navtex_toggle_state(it.cmd) {
                Some(true) => "On",
                Some(false) => "Off",
                None => "",
            };
            let right = format!("{} {state_txt}", it.key);
            format!("{:<26}{:>9}", it.label, right.trim())
        })
        .collect();
    let w = (rows.iter().map(|r| r.chars().count()).max().unwrap_or(10) as u16 + 4).min(area.width);
    let h = (items.len() as u16 + 2).min(area.height.saturating_sub(1));
    let x = x0.min(area.x + area.width - w);
    let r = Rect::new(x, bar.y + 1, w, h);
    frame.render_widget(Clear, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true));
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(r, HitTarget::NavtexMenuFrame);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .take(inner.height as usize)
        .map(|(i, t)| {
            hits.push(
                Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
                HitTarget::NavtexMenuItem(top, i),
            );
            let style = if i == item {
                Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
            } else {
                theme.text_style()
            };
            Line::from(Span::styled(
                cell(&format!(" {t}"), inner.width as usize),
                style,
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_stacks_its_parts() {
        let l = layout(Rect::new(0, 0, 100, 30), false, false, true);
        assert_eq!(l.menu, Rect::new(0, 0, 100, 1));
        assert_eq!(l.status, Rect::new(0, 1, 100, 1));
        assert_eq!(l.live, Rect::new(0, 2, 100, LIVE_ROWS + 2));
        assert_eq!(l.list.y, 2 + LIVE_ROWS + 2);
        assert_eq!(l.fkeys, Rect::new(0, 29, 100, 1));
        let d = layout(Rect::new(0, 0, 200, 40), true, true, false);
        assert!(d.live.is_empty());
        assert_eq!(d.list.y, d.detail.y, "beside on a wide view");
        let small = layout(Rect::new(0, 0, 60, 12), true, true, true);
        assert!(small.live.is_empty(), "a small view gives the live text up");
    }

    #[test]
    fn a_tiny_view_does_not_panic() {
        for h in 0..12 {
            let _ = layout(Rect::new(0, 0, 20, h), true, true, true);
        }
        for w in 0..30 {
            let _ = columns(w);
        }
    }

    #[test]
    fn text_keeps_its_lines() {
        assert_eq!(
            hard_wrap("AB\n\nCDEFGHIJKL", 8),
            ["AB", "", "CDEFGHIJ", "KL"]
        );
    }
}
