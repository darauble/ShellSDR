//! The WSJT view (spec 71.6): the tabs, the active VFO's channels and
//! worker on one line, the clock check and the filters on the next, the
//! tab's list, and the function keys.
//!
//! - **Decodes**: every WSJT VFO's latest decodes, newest at the bottom, a
//!   line between slots, CQs bold, watched calls in the accent.
//! - **Stations**: each call heard today, the last heard first.
//! - **Regulars**: the calls heard over the days (spec 61), the list
//!   with the selected call's detail below.
//! - **Balloons**: each balloon heard today (followed first): its last fix.
//! - **Channels**: the active VFO's channels: level, slots, decodes.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

use crate::app::AppState;
use crate::dsc::time;
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::theme::Theme;
use crate::wsjt::Status;
use crate::wsjt::record::Record;
use crate::wsjt::service::{DT_WARN_S, Tab, WsjtService};
use crate::wsjt_app::{FKEYS, fkey_label};

/// The status line: the channels decoded, those left out, the worker.
pub fn status_line(st: Option<&Status>) -> String {
    let Some(st) = st else {
        return "Waiting for the receiver".into();
    };
    let mut parts = Vec::new();
    parts.push(match st.channels.len() {
        0 => "No dial in the span".to_string(),
        1 => format!("1 channel: {}", st.channels[0].0.name()),
        n if n <= 4 => format!(
            "{n} channels: {}",
            st.channels
                .iter()
                .map(|c| c.0.name())
                .collect::<Vec<_>>()
                .join(", ")
        ),
        n => format!("{n} channels"),
    });
    if !st.on_center.is_empty() {
        let names: Vec<String> = st.on_center.iter().map(|d| d.name()).collect();
        parts.push(format!("on the center: {}", names.join(", ")));
    }
    if st.over > 0 {
        parts.push(format!("{} more past the limit", st.over));
    }
    if !st.depth.is_empty() {
        let d: Vec<String> = st
            .depth
            .iter()
            .map(|(s, d)| format!("{} {d}", s.name()))
            .collect();
        parts.push(d.join(" "));
    }
    if st.pending > 0 {
        parts.push(format!("decoding {}", st.pending));
    }
    if st.dropped > 0 {
        parts.push(format!("{} slots dropped", st.dropped));
    }
    parts.join(" · ")
}

/// A decode as WSJT-X prints it, with the mode and the dial.
pub fn decode_line(r: &Record, offset: i32) -> String {
    let t = time::local_time(r.utc, offset);
    let km = r.km.map(|k| format!(" {k:.0} km")).unwrap_or_default();
    format!(
        "{t} {:<w$} {:>8.1} {:>4.0} {:>4.1} {:>5.0} {}{km}",
        r.sub.name(),
        r.dial_hz / 1000.0,
        r.snr_db,
        r.dt_s,
        r.af_hz,
        r.text,
        w = MODE_W
    )
}

/// The mode column: the longest name (`FST4W-120`).
const MODE_W: usize = 9;

fn cell(s: &str, w: usize) -> String {
    let mut out: String = s.chars().take(w).collect();
    let n = out.chars().count();
    out.extend(std::iter::repeat_n(' ', w.saturating_sub(n)));
    out
}

pub fn render_wsjt_view(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let Some(svc) = state.wsjt.as_ref() else {
        frame.render_widget(Paragraph::new("(starting)").style(theme.dim_style()), area);
        return;
    };
    if area.height < 5 {
        return;
    }
    hits.push(area, HitTarget::WsjtView);
    let row = |i: u16| Rect::new(area.x, area.y + i, area.width, 1);
    render_tabs(frame, row(0), svc, theme, hits);
    let vfo = &state.radio.active().name;
    frame.render_widget(
        Paragraph::new(Span::styled(
            status_line(svc.status(vfo)),
            theme.text_style(),
        )),
        row(1),
    );
    frame.render_widget(Paragraph::new(second_line(svc, theme)), row(2));
    let body = Rect::new(area.x, area.y + 3, area.width, area.height - 4);
    match svc.tab {
        Tab::Decodes => render_decodes(frame, body, svc, theme, hits),
        Tab::Stations => render_stations(frame, body, svc, theme, hits),
        Tab::Balloons => render_balloons(frame, body, svc, theme, hits),
        Tab::Channels => render_channels(frame, body, svc, svc.status(vfo), theme),
        Tab::Regulars => render_regulars(frame, body, svc, theme, hits),
    }
    render_fkeys(frame, row(area.height - 1), svc, theme, hits);
}

fn second_line<'a>(svc: &WsjtService, theme: &Theme) -> Line<'a> {
    let mut spans = vec![match svc.clock_dt() {
        Some(dt) if dt.abs() > DT_WARN_S => Span::styled(
            format!("Clock off by {dt:+.1} s: set it (NTP), FT8 stops near 2.5 s"),
            theme
                .text_style()
                .add_modifier(Modifier::BOLD | Modifier::REVERSED),
        ),
        Some(dt) => Span::styled(format!("Clock DT {dt:+.1} s"), theme.dim_style()),
        None => Span::styled("Clock DT: too few decodes yet", theme.dim_style()),
    }];
    let mut flags: Vec<String> = Vec::new();
    if !svc.follow && svc.tab == Tab::Decodes {
        flags.push("held".into());
    }
    if let Some(f) = svc.filter {
        flags.push(format!("{} only", f.name()));
    }
    if svc.cq_only {
        flags.push("CQs only".into());
    }
    if svc.watched_only {
        flags.push("watched only".into());
    }
    if let Some(c) = &svc.call_only {
        flags.push(format!("{c} only (Esc: all)"));
    }
    if !svc.is_today() {
        flags.push(format!("day {}", svc.day()));
    }
    if !svc.prefs().watch.is_empty() {
        flags.push(format!("watch: {}", svc.prefs().watch.join(" ")));
    }
    if !svc.prefs().sound {
        flags.push("bell off".into());
    }
    if !flags.is_empty() {
        spans.push(Span::styled(
            format!(" · {}", flags.join(" · ")),
            Style::default().fg(theme.accent),
        ));
    }
    if let Some(n) = svc.notice() {
        spans.push(Span::styled(format!(" · {n}"), theme.text_style()));
    }
    Line::from(spans)
}

fn render_tabs(frame: &mut Frame, r: Rect, svc: &WsjtService, theme: &Theme, hits: &mut HitMap) {
    let tabs = [
        (Tab::Decodes, format!("Decodes ({})", svc.shown().len())),
        (
            Tab::Stations,
            format!("Stations ({})", svc.stations().len()),
        ),
        (
            Tab::Balloons,
            format!("Balloons ({})", svc.balloons().len()),
        ),
        (Tab::Channels, "Channels".to_string()),
        (Tab::Regulars, "Regulars".to_string()),
    ];
    let mut spans = vec![Span::raw(" ")];
    let mut x = r.x + 1;
    for (i, (t, label)) in tabs.iter().enumerate() {
        let on = *t == svc.tab;
        let text = if on {
            format!("[{label}]")
        } else {
            format!(" {label} ")
        };
        let w = text.chars().count() as u16;
        if x < r.x + r.width {
            hits.push(
                Rect::new(x, r.y, w.min(r.x + r.width - x), 1),
                HitTarget::WsjtTab(i as u8),
            );
        }
        let style = if on {
            theme.text_style().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.accent)
        };
        spans.push(Span::styled(text, style));
        spans.push(Span::raw("  "));
        x += w + 2;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

/// The first item to show so that `sel` is on screen, with `lines(start,
/// i)` the rows item `i` takes when the list starts at `start` (a
/// separator before it makes two).
fn first_shown(n: usize, sel: usize, room: usize, lines: impl Fn(usize, usize) -> usize) -> usize {
    let mut start = sel.saturating_sub(room.saturating_sub(1));
    while start < sel {
        let used: usize = (start..=sel).map(|i| lines(start, i)).sum();
        if used <= room {
            break;
        }
        start += 1;
    }
    start.min(n.saturating_sub(1))
}

fn render_decodes(frame: &mut Frame, r: Rect, svc: &WsjtService, theme: &Theme, hits: &mut HitMap) {
    let header = format!(
        "{:<8} {:<4} {:>8} {:>4} {:>4} {:>5} Message",
        "Time", "Mode", "Dial", "SNR", "DT", "AF"
    );
    let mut lines = vec![Line::from(Span::styled(
        cell(&header, r.width as usize),
        theme.dim_style(),
    ))];
    let room = (r.height as usize).saturating_sub(1);
    svc.rows.set(room);
    let shown = svc.shown();
    if shown.is_empty() {
        lines.push(Line::from(Span::styled(
            "(nothing decoded yet: a slot is 15 s, WSPR 2 min)",
            theme.dim_style(),
        )));
        frame.render_widget(Paragraph::new(lines), r);
        return;
    }
    let slot = |i: usize| (shown[i].utc, shown[i].sub);
    let rows_of = |start: usize, i: usize| 1 + usize::from(i > start && slot(i) != slot(i - 1));
    let sel = svc.sel.min(shown.len() - 1);
    let start = first_shown(shown.len(), sel, room, rows_of);
    let tz = svc.tz();
    let mut y = r.y + 1;
    for (i, rec) in shown.iter().enumerate().skip(start) {
        let need = rows_of(start, i);
        if lines.len() - 1 + need > room {
            break;
        }
        if need == 2 {
            lines.push(Line::from(Span::styled(
                "─".repeat(r.width as usize),
                theme.dim_style(),
            )));
            y += 1;
        }
        let off = time::offset_at(tz, rec.utc);
        let mut style = if svc.watched(rec) {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else if rec.cq {
            theme.text_style().add_modifier(Modifier::BOLD)
        } else {
            theme.text_style()
        };
        if i == sel {
            style = style.add_modifier(Modifier::REVERSED);
        }
        hits.push(Rect::new(r.x, y, r.width, 1), HitTarget::WsjtRow(i));
        lines.push(Line::from(Span::styled(
            cell(&decode_line(rec, off), r.width as usize),
            style,
        )));
        y += 1;
    }
    frame.render_widget(Paragraph::new(lines), r);
}

fn render_stations(
    frame: &mut Frame,
    r: Rect,
    svc: &WsjtService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let header = format!(
        "{:<11} {:<6} {:>6} {:>5} {:>5} {:<13} Last",
        "Call", "Grid", "km", "Heard", "Best", "Modes"
    );
    let mut lines = vec![Line::from(Span::styled(
        cell(&header, r.width as usize),
        theme.dim_style(),
    ))];
    let room = (r.height as usize).saturating_sub(1);
    svc.rows.set(room);
    let st = svc.stations();
    if st.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no station heard today)",
            theme.dim_style(),
        )));
        frame.render_widget(Paragraph::new(lines), r);
        return;
    }
    let sel = svc.st_sel.min(st.len() - 1);
    let start = first_shown(st.len(), sel, room, |_, _| 1);
    let tz = svc.tz();
    for (k, s) in st.iter().enumerate().skip(start).take(room) {
        let modes: Vec<&str> = s.subs.iter().map(|m| m.name()).collect();
        let km = s.km.map(|k| format!("{k:.0}")).unwrap_or_default();
        let watched = svc.prefs().watch.contains(&s.call);
        let text = format!(
            "{:<11} {:<6} {:>6} {:>5} {:>5.0} {:<13} {}{}",
            s.call,
            s.grid,
            km,
            s.count,
            s.best_snr,
            modes.join(" "),
            time::local_time(s.last, time::offset_at(tz, s.last)),
            if watched { "  watched" } else { "" }
        );
        let mut style = if watched {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.text_style()
        };
        if k == sel {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let y = r.y + 1 + (k - start) as u16;
        hits.push(Rect::new(r.x, y, r.width, 1), HitTarget::WsjtRow(k));
        lines.push(Line::from(Span::styled(
            cell(&text, r.width as usize),
            style,
        )));
    }
    frame.render_widget(Paragraph::new(lines), r);
}

fn render_balloons(
    frame: &mut Frame,
    r: Rect,
    svc: &WsjtService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let header = format!(
        "{:<10} {:<8} {:<6} {:>6} {:>6} {:>5} {:>4} {:>4} {:>5} Scheme",
        "Balloon", "Last", "Grid", "Alt m", "km", "V", "°C", "kn", "Fixes"
    );
    let mut lines = vec![Line::from(Span::styled(
        cell(&header, r.width as usize),
        theme.dim_style(),
    ))];
    // the last row tells the selected balloon's detail
    let room = (r.height as usize).saturating_sub(2);
    svc.rows.set(room);
    let bl = svc.balloons();
    if bl.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no balloon heard today; F4 lists the balloons to follow)",
            theme.dim_style(),
        )));
        frame.render_widget(Paragraph::new(lines), r);
        return;
    }
    let sel = svc.b_sel.min(bl.len() - 1);
    let start = first_shown(bl.len(), sel, room, |_, _| 1);
    let tz = svc.tz();
    let opt = |x: Option<String>| x.unwrap_or_else(|| "-".into());
    for (k, b) in bl.iter().enumerate().skip(start).take(room) {
        let f = &b.fix;
        let scheme = match f.channel {
            Some(c) => format!("{} ch {c}", f.scheme.name()),
            None => f.scheme.name().to_string(),
        };
        let text = format!(
            "{:<10} {:<8} {:<6} {:>6} {:>6} {:>5} {:>4} {:>4} {:>5} {scheme}{}",
            b.key,
            time::local_time(b.utc, time::offset_at(tz, b.utc)),
            f.grid,
            f.alt_m,
            opt(b.km.map(|k| format!("{k:.0}"))),
            opt(f.volt.map(|v| format!("{v:.2}"))),
            opt(f.temp_c.map(|t| t.to_string())),
            opt(f.speed_kn.map(|t| t.to_string())),
            b.fixes,
            if f.tracked { "  followed" } else { "" }
        );
        let mut style = if f.tracked {
            Style::default()
                .fg(theme.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.text_style()
        };
        if k == sel {
            style = style.add_modifier(Modifier::REVERSED);
        }
        let y = r.y + 1 + (k - start) as u16;
        hits.push(Rect::new(r.x, y, r.width, 1), HitTarget::WsjtRow(k));
        lines.push(Line::from(Span::styled(
            cell(&text, r.width as usize),
            style,
        )));
    }
    let b = bl[sel];
    let f = &b.fix;
    let who = if f.tracked {
        "followed".to_string()
    } else if !f.call.is_empty() {
        "call guessed: the one regular message in its lane".to_string()
    } else {
        "no regular message to pair: F4 to follow it by its call".to_string()
    };
    let pos = match (f.lat, f.lon) {
        (Some(la), Some(lo)) => format!("{la:.2}, {lo:.2}"),
        _ => "position: 5th and 6th locator characters only".into(),
    };
    let mut detail = format!(
        "{} · {pos} · GPS {} · {:.0} dB on {:.1} kHz · {who}",
        b.key,
        match f.gps {
            Some(true) => "valid",
            Some(false) => "not valid",
            None => "-",
        },
        b.snr_db,
        b.dial_hz / 1000.0
    );
    // the last extended message (71.19)
    if let Some(e) = &f.ext {
        detail = format!("{} · {}", e.text(), detail);
    }
    frame.render_widget(
        Paragraph::new(lines),
        Rect::new(r.x, r.y, r.width, r.height.saturating_sub(1)),
    );
    if r.height > 1 {
        frame.render_widget(
            Paragraph::new(Span::styled(
                cell(&detail, r.width as usize),
                theme.dim_style(),
            )),
            Rect::new(r.x, r.y + r.height - 1, r.width, 1),
        );
    }
}

fn render_regulars(
    frame: &mut Frame,
    r: Rect,
    svc: &WsjtService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let fields = crate::wsjt_app::regular_detail_fields(svc).unwrap_or_default();
    // the detail below, when there is room for both
    let detail_h = if r.height >= 14 {
        (fields.len() as u16).min(r.height / 2)
    } else {
        0
    };
    let list = Rect::new(r.x, r.y, r.width, r.height - detail_h);
    let rows = (list.height as usize).saturating_sub(3).max(1);
    svc.rows.set(rows);
    let watched = |g: &crate::regulars::Regular| svc.prefs().watch.iter().any(|w| w == g.id());
    let cols = crate::ui::regulars_view::Columns {
        id_head: "CALL",
        id_w: 10,
        what: "calls",
        who: &crate::wsjt_app::regular_who,
        watched: &watched,
        hint: " Enter: its decodes  F4: watch  s: sort  n: new/gone  p: period ",
    };
    let book = svc.regulars();
    let top = book
        .selected_row()
        .map_or(0, |s| (s + 1).saturating_sub(rows));
    crate::ui::regulars_view::render_list(
        frame,
        list,
        book,
        &cols,
        svc.tz(),
        top,
        true,
        theme,
        hits,
        HitTarget::WsjtView,
        HitTarget::WsjtRow,
    );
    if detail_h > 0 {
        let label_w = fields
            .iter()
            .map(|(l, _)| l.chars().count())
            .max()
            .unwrap_or(0);
        let lines: Vec<Line> = fields
            .iter()
            .map(|(l, v)| {
                Line::from(vec![
                    Span::styled(format!(" {l:<label_w$}  "), theme.dim_style()),
                    Span::styled(v.clone(), theme.text_style()),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines),
            Rect::new(r.x, r.y + list.height, r.width, detail_h),
        );
    }
}

fn render_channels(
    frame: &mut Frame,
    r: Rect,
    svc: &WsjtService,
    st: Option<&Status>,
    theme: &Theme,
) {
    let header = format!(
        "{:<14} {:>6} {:>6} {:>8} {:>5}  Last slot",
        "Channel", "Level", "Slots", "Decodes", "Last"
    );
    let mut lines = vec![Line::from(Span::styled(
        cell(&header, r.width as usize),
        theme.dim_style(),
    ))];
    let tz = svc.tz();
    for (dial, level) in st.map(|s| s.channels.as_slice()).unwrap_or_default() {
        let c = svc
            .channel_counts()
            .get(&(dial.hz.round() as u64, dial.sub))
            .copied()
            .unwrap_or_default();
        let last = if c.slots > 0 {
            format!(
                "{} ({:.1} s to decode)",
                time::local_time(c.last_utc, time::offset_at(tz, c.last_utc)),
                c.last_ms / 1000.0
            )
        } else {
            "waiting for the first slot".into()
        };
        let text = format!(
            "{:<14} {:>6.0} {:>6} {:>8} {:>5}  {last}",
            dial.name(),
            level,
            c.slots,
            c.decodes,
            c.last
        );
        lines.push(Line::from(Span::styled(
            cell(&text, r.width as usize),
            theme.text_style(),
        )));
    }
    if let Some(st) = st {
        for d in &st.on_center {
            lines.push(Line::from(Span::styled(
                format!(
                    "{:<14} not decoded: the band's center is in its audio (move the center)",
                    d.name()
                ),
                theme.dim_style(),
            )));
        }
        if st.over > 0 {
            lines.push(Line::from(Span::styled(
                format!("{} more dials in the span past the limit of 64", st.over),
                theme.dim_style(),
            )));
        }
    }
    let totals: Vec<String> = svc
        .counts()
        .iter()
        .map(|(s, (d, n))| format!("{} {d} decodes in {n} slots", s.name()))
        .collect();
    if !totals.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("Since start: {}", totals.join(" · ")),
            theme.dim_style(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), r);
}

fn render_fkeys(frame: &mut Frame, r: Rect, svc: &WsjtService, theme: &Theme, hits: &mut HitMap) {
    let n = FKEYS.len() as u16;
    let cellw = (r.width / n).max(4);
    let label_style = Style::default().fg(theme.editing_fg).bg(theme.editing_bg);
    let mut spans = Vec::new();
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
            cell(&fkey_label(*cmd, Some(svc)), room),
            label_style,
        ));
        hits.push(Rect::new(x, r.y, w, 1), HitTarget::WsjtFKey(*k));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wsjt::{Dial, Sub};

    #[test]
    fn the_status_line_says_what_is_decoded_and_what_not() {
        assert_eq!(status_line(None), "Waiting for the receiver");
        let st = Status {
            channels: vec![
                (Dial::new(14_074_000.0, Sub::Ft8), -60.0),
                (Dial::new(14_095_600.0, Sub::Wspr), -70.0),
            ],
            on_center: vec![Dial::new(14_080_000.0, Sub::Ft4)],
            over: 0,
            pending: 1,
            dropped: 3,
            threads: 1,
            depth: vec![(Sub::Ft8, "Fast".into()), (Sub::Wspr, "Normal".into())],
        };
        assert_eq!(
            status_line(Some(&st)),
            "2 channels: FT8 14074, WSPR 14095.6 · on the center: FT4 14080 · FT8 Fast WSPR Normal · decoding 1 · 3 slots dropped"
        );
    }

    #[test]
    fn the_window_keeps_the_selection_on_screen() {
        // 10 items, a separator before every even one after the first, 5 rows
        let lines = |start: usize, i: usize| 1 + usize::from(i > start && i.is_multiple_of(2));
        assert_eq!(first_shown(10, 9, 5, lines), 6, "6, 7, sep, 8, 9");
        assert_eq!(first_shown(10, 0, 5, lines), 0);
        assert_eq!(first_shown(10, 3, 5, |_, _| 1), 0);
        assert_eq!(first_shown(10, 7, 5, |_, _| 1), 3);
    }
}
