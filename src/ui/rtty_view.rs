//! The RTTY Work Area view (0.4.29): a menu bar (F9), two status lines (the
//! pair, the tuning and the squelch; a notice or the day in view), then
//! Messages (0.4.31: the day's entries over the selected one's text) or
//! Live (everything received, the newest at the bottom), and the
//! function-key bar.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::app::AppState;
use crate::navtex::frame::Kind;
use crate::rtty::messages::Row;
use crate::rtty_app::{FKEYS, MENUS, RttyCmd, RttyMode, RttyPart};
use crate::ui::digital_view::{cell, wrap};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::theme::Theme;
use crate::vfo::types::rtty as rtype;

/// The view's regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RttyLayout {
    pub menu: Rect,
    pub status: Rect,
    pub text: Rect,
    pub fkeys: Rect,
}

pub fn layout(area: Rect) -> RttyLayout {
    let row = |y: u16, h: u16| Rect::new(area.x, y, area.width, h);
    let bottom = area.y + area.height;
    let menu = row(area.y, 1.min(area.height));
    let fkeys = if area.height >= 2 {
        row(bottom - 1, 1)
    } else {
        Rect::default()
    };
    let y = menu.y + menu.height;
    let end = fkeys.y.max(y);
    let status = row(y, 2.min(end - y));
    let text = row(status.y + status.height, end - status.y - status.height);
    RttyLayout {
        menu,
        status,
        text,
        fkeys,
    }
}

/// Draw the RTTY view into `area`.
pub fn render_rtty_view(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    hits.push(area, HitTarget::RttyView);
    let l = layout(area);
    render_menu_bar(frame, l.menu, state, theme, hits);
    render_status(frame, l.status, state, theme);
    match state.rtty_ui.mode {
        RttyMode::Live => render_text(frame, l.text, state, theme),
        RttyMode::Messages => render_messages(frame, l.text, state, theme),
        RttyMode::Regulars => render_regulars(frame, l.text, state, theme, hits),
    }
    render_fkeys(frame, l.fkeys, state, theme, hits);
    if let Some((top, item)) = state.rtty_ui.menu {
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
        let open = state.rtty_ui.menu.is_some_and(|(top, _)| top == i);
        let style = if open {
            Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
        } else {
            theme.text_style()
        };
        hits.push(Rect::new(x, r.y, w, 1), HitTarget::RttyMenuTitle(i));
        spans.push(Span::styled(t, style));
        x += w;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

/// The two status lines.
pub fn status_lines(state: &AppState) -> (String, String) {
    let c = rtype::config(&state.radio.active().type_settings());
    let head = format!(
        "RTTY {} Bd {} Hz{}",
        c.pair.name().split('/').next().unwrap_or(""),
        c.pair.name().split('/').nth(1).unwrap_or(""),
        if c.reverse { " reverse" } else { "" }
    );
    let st = state.rtty.as_ref().map(|s| s.status()).unwrap_or_default();
    let afc = if c.afc {
        format!("AFC {:+.1} Hz", st.afc_hz)
    } else {
        "AFC off".into()
    };
    let bars = (st.snr_db / 4.0).round().clamp(0.0, 8.0) as usize;
    let meter: String = "█".repeat(bars) + &"░".repeat(8 - bars);
    let sql = if c.squelch_db <= 0.0 {
        "SQL off".to_string()
    } else {
        format!(
            "SQL {:.0} dB {}",
            c.squelch_db,
            if st.snr_db >= c.squelch_db {
                "open"
            } else {
                "shut"
            }
        )
    };
    let a = format!(
        "{head}  {afc}  S/N {meter} {:.0} dB  {sql}  {}{}",
        st.snr_db,
        if st.sync { "SYNC" } else { "no sync" },
        if c.uos { "  UOS" } else { "" }
    );
    let b = if let Some((n, _)) = &state.rtty_ui.notice {
        n.clone()
    } else if state.rtty_ui.mode == RttyMode::Regulars {
        "Regulars: the stations heard on many days (hours UTC); r Messages".into()
    } else if state.rtty_ui.mode == RttyMode::Live {
        if state.rtty_ui.back > 0 {
            "Live, holding: End follows the newest text; v Messages".into()
        } else {
            "Live: everything as it comes; v Messages, F2 saves this text".into()
        }
    } else {
        match state.rtty_log.as_ref() {
            Some(l) => {
                let (day, today) = l.day();
                let n = l.len();
                format!(
                    "Messages {day}{}: {n} entr{}  v Live  p/n day  Tab list/text{}",
                    if today { " (today)" } else { "" },
                    if n == 1 { "y" } else { "ies" },
                    if l.follow() { "" } else { "  End follows" }
                )
            }
            None => "Messages".into(),
        }
    };
    (a, b)
}

fn render_status(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme) {
    if r.is_empty() {
        return;
    }
    let (a, b) = status_lines(state);
    let w = r.width as usize;
    let mut lines = vec![Line::from(Span::styled(
        cell(&a, w),
        theme.text_style().add_modifier(Modifier::BOLD),
    ))];
    if r.height > 1 {
        let style = if state.rtty_ui.notice.is_some() {
            Style::default().fg(theme.accent)
        } else {
            theme.dim_style()
        };
        lines.push(Line::from(Span::styled(cell(&b, w), style)));
    }
    frame.render_widget(Paragraph::new(lines), r);
}

fn render_text(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme) {
    if r.is_empty() {
        return;
    }
    let ui = &state.rtty_ui;
    ui.rows.set(r.height as usize);
    let Some(svc) = state.rtty.as_ref() else {
        return;
    };
    let w = r.width as usize;
    let want = r.height as usize + ui.back;
    // wrapped rows from the newest back, just as many as needed
    let mut rows: Vec<String> = Vec::new();
    let mut all = true;
    for line in svc.lines().iter().rev() {
        for row in wrap(line, w).into_iter().rev() {
            rows.push(row);
        }
        if rows.len() > want {
            all = false;
            break;
        }
    }
    let total = rows.len();
    ui.back_max.set(if all {
        total.saturating_sub(r.height as usize)
    } else {
        usize::MAX
    });
    let back = ui.back.min(total.saturating_sub(r.height as usize));
    let lines: Vec<Line> = rows
        .iter()
        .skip(back)
        .take(r.height as usize)
        .rev()
        .map(|t| Line::from(Span::styled(t.clone(), theme.text_style())))
        .collect();
    let pad = (r.height as usize).saturating_sub(lines.len());
    let mut out = vec![Line::from(""); pad];
    out.extend(lines);
    frame.render_widget(Paragraph::new(out), r);
}

/// A list row: `06:00:12  Msg 388 ✓  7646.0  FQEW77 EDZW 300600  WEATHER ...`
/// (`✓` closed by NNNN, `✗` cut off, `…` being received).
pub fn row_text(r: &Row) -> String {
    let kind = match r.kind {
        Kind::Message if r.id.is_empty() => "Msg".to_string(),
        Kind::Message => format!("Msg {}", r.id),
        Kind::Text => "Text".to_string(),
    };
    let flag = if r.open {
        '…'
    } else if r.kind == Kind::Text {
        ' '
    } else if r.complete {
        '✓'
    } else {
        '✗'
    };
    let mut s = format!(
        "{}  {kind:<9}{flag} {:>8.1}  {:<8}  {}",
        crate::dsc::time::local_time(r.start, 0),
        r.khz,
        r.vfo,
        r.title
    );
    if !r.subject.is_empty() {
        s.push_str("  ");
        s.push_str(&r.subject);
    }
    s
}

/// The rows the list takes in a text area `h` high.
/// Who an RTTY regular is: the station and its country.
pub fn regular_who(g: &crate::regulars::Regular) -> String {
    let first = |p: &str| g.tags_of(p).into_iter().next().map(|(t, _)| t);
    match (first("name:"), first("country:")) {
        (Some(n), Some(c)) => format!("{n}, {c}"),
        (Some(n), None) => n,
        _ => "(not in the station table)".into(),
    }
}

/// The detail of the selected regular.
pub fn regular_detail_fields(log: &crate::rtty::messages::Log) -> Option<Vec<(String, String)>> {
    use crate::ui::regulars_view::counted;
    crate::ui::regulars_view::detail_fields(
        log.regulars(),
        "Call",
        &regular_who,
        &|g| {
            let mut f = vec![
                ("Found".to_string(), counted(g, "how:", 3)),
                ("Bulletins".to_string(), counted(g, "bulletin:", 8)),
                ("Origins".to_string(), counted(g, "origin:", 4)),
                ("Pairs".to_string(), counted(g, "pair:", 4)),
            ];
            f.retain(|(_, v)| !v.is_empty());
            f
        },
        log.tz(),
    )
}

/// The Regulars list over the selected one's detail.
fn render_regulars(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    let Some(log) = state.rtty_log.as_ref() else {
        return;
    };
    if r.height < 6 {
        return;
    }
    let book = log.regulars();
    let detail = regular_detail_fields(log).unwrap_or_default();
    let dh = (detail.len() as u16 + 2).min(r.height / 2);
    let list = Rect::new(r.x, r.y, r.width, r.height - dh);
    let rows = list.height.saturating_sub(3) as usize;
    state.rtty_ui.list_rows.set(rows);
    let sel = book.selected_row().unwrap_or(0);
    let top = sel.saturating_sub(rows.saturating_sub(1));
    let cols = crate::ui::regulars_view::Columns {
        id_head: "CALL",
        id_w: 8,
        what: "stations",
        who: &regular_who,
        watched: &|_| false,
        hint: " Enter: last heard  s: sort  n: new/gone  p: period  r: messages ",
    };
    crate::ui::regulars_view::render_list(
        frame,
        list,
        book,
        &cols,
        log.tz(),
        top,
        state.nav.focus == crate::ui::nav::Focus::WorkArea,
        theme,
        hits,
        HitTarget::RttyView,
        |_| HitTarget::RttyView,
    );
    let d = Rect::new(r.x, r.y + list.height, r.width, dh);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(false))
        .title(" Regular details ");
    let inner = block.inner(d);
    frame.render_widget(block, d);
    let label_w = detail
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0);
    let lines: Vec<Line> = detail
        .iter()
        .map(|(l, v)| {
            Line::from(Span::styled(
                cell(&format!("{l:label_w$} : {v}"), inner.width as usize),
                theme.text_style(),
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

fn list_height(h: u16, entries: usize) -> u16 {
    let want = (entries as u16).max(1);
    want.min((h / 3).clamp(3, 12)).min(h.saturating_sub(3))
}

fn render_messages(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme) {
    if r.is_empty() {
        return;
    }
    let ui = &state.rtty_ui;
    let Some(log) = state.rtty_log.as_ref() else {
        return;
    };
    let w = r.width as usize;
    let n = log.len();
    let lh = list_height(r.height, n);
    ui.list_rows.set(lh as usize);
    let sel = log.selected();
    let top = match sel {
        Some(i) if i >= lh as usize => i + 1 - lh as usize,
        _ => 0,
    };
    let list_focus = ui.part == RttyPart::List;
    let mut lines: Vec<Line> = Vec::new();
    if n == 0 {
        lines.push(Line::from(Span::styled(
            cell("No entries on this day yet", w),
            theme.dim_style(),
        )));
    }
    for i in top..(top + lh as usize).min(n) {
        let Some(row) = log.row(i) else { break };
        let style = if Some(i) == sel {
            if list_focus {
                Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
            } else {
                theme.text_style().add_modifier(Modifier::REVERSED)
            }
        } else if row.kind == Kind::Text {
            theme.dim_style()
        } else {
            theme.text_style()
        };
        lines.push(Line::from(Span::styled(cell(&row_text(&row), w), style)));
    }
    frame.render_widget(Paragraph::new(lines), Rect::new(r.x, r.y, r.width, lh));
    // the rule: what the text below is
    let rule_y = r.y + lh;
    let head = match sel.and_then(|i| log.row(i)) {
        Some(row) => {
            let what = match row.kind {
                Kind::Message if row.id.is_empty() => "Message".to_string(),
                Kind::Message => format!("Message {}", row.id),
                Kind::Text => "Text".to_string(),
            };
            let state_txt = if row.open {
                ", being received"
            } else if row.kind == Kind::Text {
                ""
            } else if row.complete {
                ", complete"
            } else {
                ", incomplete"
            };
            // which station sent it (spec 52)
            let st = sel
                .map(|i| log.station_line(i, state.location))
                .unwrap_or_default();
            let st = if st.is_empty() {
                st
            } else {
                format!(" · {st}")
            };
            format!(
                "── {what}, {} to {} UTC{state_txt}{st} ",
                crate::dsc::time::local_time(row.start, 0),
                crate::dsc::time::local_time(row.end, 0)
            )
        }
        None => "── ".into(),
    };
    let rule: String = head.chars().chain(std::iter::repeat('─')).take(w).collect();
    let rule_style = if list_focus {
        theme.dim_style()
    } else {
        Style::default().fg(theme.accent)
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(rule, rule_style))),
        Rect::new(r.x, rule_y, r.width, 1.min(r.height - lh)),
    );
    // the text
    let dy = rule_y + 1;
    let dh = (r.y + r.height).saturating_sub(dy);
    ui.detail_rows.set(dh as usize);
    let text = sel.and_then(|i| log.text(i)).unwrap_or("");
    let rows: Vec<String> = text.lines().flat_map(|l| wrap(l, w)).collect();
    let max = rows.len().saturating_sub(dh as usize);
    ui.detail_max.set(max);
    let first = ui.detail_top.min(max);
    let out: Vec<Line> = rows
        .iter()
        .skip(first)
        .take(dh as usize)
        .map(|t| Line::from(Span::styled(t.clone(), theme.text_style())))
        .collect();
    frame.render_widget(Paragraph::new(out), Rect::new(r.x, dy, r.width, dh));
}

fn fkey_label(cmd: RttyCmd, state: &AppState) -> String {
    let c = rtype::config(&state.radio.active().type_settings());
    match cmd {
        RttyCmd::Help => "Help".into(),
        RttyCmd::Save => "Save".into(),
        RttyCmd::NextPair => "Pair".into(),
        RttyCmd::Reverse => if c.reverse { "REV" } else { "rev" }.into(),
        RttyCmd::Afc => if c.afc { "AFC" } else { "afc" }.into(),
        RttyCmd::AddPair => "Add".into(),
        RttyCmd::SqlDown => "Sql-".into(),
        RttyCmd::SqlUp => "Sql+".into(),
        RttyCmd::Menu => "Menu".into(),
        _ => String::new(),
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
            cell(&fkey_label(*cmd, state), room),
            label_style,
        ));
        hits.push(Rect::new(x, r.y, w, 1), HitTarget::RttyFKey(*k));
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
            let state_txt = match state.rtty_toggle_state(it.cmd) {
                Some(true) => "On",
                Some(false) => "Off",
                None => "",
            };
            let right = format!("{} {state_txt}", it.key);
            format!("{:<20}{:>10}", it.label, right.trim())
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
    hits.push(r, HitTarget::RttyMenuFrame);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .take(inner.height as usize)
        .map(|(i, t)| {
            hits.push(
                Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
                HitTarget::RttyMenuItem(top, i),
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
    use crate::vfo::types::{DataItem, RTTY};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn screen(s: &AppState, w: u16, h: u16) -> String {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let theme = Theme::builtin_retro();
        let mut hits = HitMap::default();
        t.draw(|f| render_rtty_view(f, f.area(), s, &theme, &mut hits))
            .unwrap();
        let buf = t.backend().buffer().clone();
        (0..h)
            .map(|y| {
                (0..w)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_view_shows_the_tuning_the_text_and_the_keys() {
        let mut s = AppState::default();
        s.radio.set_type(RTTY);
        s.vfo_view_visible = true;
        s.sync_rtty(0);
        s.rtty_ui.mode = RttyMode::Live;
        s.rtty_receive(
            vec![DataItem::RttyText {
                text: "CQ CQ CQ DE DDK2 DDH7 DDK9\nFREQUENCIES 4583 KHZ 7646 KHZ".into(),
                afc_hz: 9.5,
                snr_db: 31.0,
                sync: true,
            }],
            1.0,
        );
        let out = screen(&s, 100, 12);
        assert!(out.contains(" Text  Modem  Pairs  Help"), "{out}");
        assert!(
            out.contains("RTTY 50 Bd 450 Hz  AFC +9.5 Hz  S/N ████████ 31 dB  SQL 5 dB open  SYNC"),
            "{out}"
        );
        let rows: Vec<&str> = out.lines().collect();
        assert!(rows[9].starts_with("CQ CQ CQ DE DDK2 DDH7 DDK9"), "{out}");
        assert!(
            rows[10].starts_with("FREQUENCIES 4583 KHZ 7646 KHZ"),
            "{out}"
        );
        assert!(
            rows[11].contains("1Help") && rows[11].contains("3Pair") && rows[11].contains("6Add"),
            "{out}"
        );
    }

    #[test]
    fn messages_list_the_entries_over_the_selected_text() {
        let mut s = AppState::default();
        s.radio.set_type(RTTY);
        s.vfo_view_visible = true;
        let dir = std::env::temp_dir().join(format!("shellsdr-rttyview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut set = s.radio.active().type_settings();
        set.insert(rtype::MESSAGE_DIR.into(), dir.display().to_string().into());
        s.radio.set_active_type_settings(&set);
        s.radio.active_mut_freq(7_646_000);
        let t0 = 1_796_018_400.0;
        s.sync_rtty(t0 as i64);
        for (t, text) in [
            (t0, "RYRYRYRYRY\nCQ CQ CQ DE DDK2 DDH7 DDK9\n"),
            (
                t0 + 12.0,
                "ZCZC 388\nFQEW77 EDZW 300600\n\nWEATHER AND SEA BULLETIN\nMO 30. 12Z: S-SW 7\nNNNN\n",
            ),
            (t0 + 60.0, "RYRYRYRYRY\n"),
        ] {
            s.rtty_receive(
                vec![DataItem::RttyText {
                    text: text.into(),
                    afc_hz: 1.0,
                    snr_db: 30.0,
                    sync: true,
                }],
                t,
            );
        }
        s.rtty_ui.part = RttyPart::List;
        s.rtty_log.as_mut().unwrap().select(1);
        let out = screen(&s, 110, 16);
        let rows: Vec<&str> = out.lines().collect();
        assert!(
            rows[2].starts_with("Messages 2026-11-30 (today): 3 entries"),
            "{out}"
        );
        assert!(
            rows[3].starts_with("06:00:00  Text         7646.0  Master    DE DDK2  DDH7 DDK9"),
            "{out}"
        );
        assert!(
            rows[4].starts_with("06:00:12  Msg 388  ✓   7646.0  Master    FQEW77 EDZW 300600  WEATHER AND SEA BULLETIN"),
            "{out}"
        );
        assert!(
            rows[5].starts_with("06:01:00  Text     …   7646.0"),
            "{out}"
        );
        assert!(rows[6].starts_with("── Message 388, 06:00:12 to "), "{out}");
        assert!(
            rows[6].contains("UTC, complete · DWD Pinneberg DDH7 (by the frequency) ──"),
            "{out}"
        );
        assert!(rows[7].starts_with("FQEW77 EDZW 300600"), "{out}");
        assert!(rows[9].starts_with("WEATHER AND SEA BULLETIN"), "{out}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
