//! The ALE Work Area view (0.6.0, spec 60.6, mockup `mockups/ale-monitor.txt`):
//! the menu bar (F9), the status line, the channels box (every ALE VFO's
//! channels, two columns), the tabs (Calls, Stations, Networks, Channels,
//! Regulars), the watch banner, the list with the detail beside or below,
//! and the function-key bar. The layout is HFDL's.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

use crate::ale::call::Kind;
use crate::ale::service::{AleService, ChannelInfo, Tab, km_text, net_text, who_text};
use crate::ale_app::{AleCmd, AlePart, FKEYS, MENUS};
use crate::app::{AppState, RunState};
use crate::ui::hfdl_view::{HfdlLayout, layout};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::nav::Focus;
use crate::ui::theme::Theme;

/// The layout for the current state.
pub fn layout_for(area: Rect, state: &AppState) -> HfdlLayout {
    let (banner, n) = match &state.ale {
        Some(s) => (s.alert().is_some(), s.channel_count()),
        None => (false, 0),
    };
    let open = state.ale_ui.detail_open
        && state
            .ale
            .as_ref()
            .is_some_and(|s| matches!(s.tab, Tab::Calls | Tab::Regulars));
    layout(area, open, banner, n.div_ceil(2))
}

/// The detail's lines wrapped to `width`.
pub fn detail_lines(state: &AppState, width: usize) -> Vec<(String, bool)> {
    let Some(fields) = state.ale.as_ref().and_then(|s| {
        if s.tab == Tab::Regulars {
            crate::ale_app::regular_detail_fields(s)
        } else {
            s.detail_fields()
        }
    }) else {
        return Vec::new();
    };
    let label_w = fields
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0)
        .min(10);
    let mut out = Vec::new();
    for (i, (l, v)) in fields.iter().enumerate() {
        let text = if l.is_empty() {
            format!("{:label_w$}   {v}", "")
        } else {
            format!("{l:label_w$} : {v}")
        };
        for x in wrap(&text, width, label_w + 3) {
            out.push((x, i == 0));
        }
    }
    out
}

pub(crate) fn wrap(text: &str, width: usize, indent: usize) -> Vec<String> {
    let width = width.max(8);
    let indent = indent.min(width / 2);
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() || out.is_empty() {
        let first = out.is_empty();
        let room = if first { width } else { width - indent };
        let end = (i + room).min(chars.len());
        let mut cut = end;
        if end < chars.len()
            && let Some(sp) = chars[i..end].iter().rposition(|c| *c == ' ')
            && sp > room / 3
        {
            cut = i + sp + 1;
        }
        let piece: String = chars[i..cut].iter().collect();
        out.push(if first {
            piece
        } else {
            format!("{}{}", " ".repeat(indent), piece)
        });
        i = cut;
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

/// `s` right-aligned in `w` columns.
fn rcell(s: &str, w: usize) -> String {
    let s: String = s.chars().take(w).collect();
    format!("{s:>w$}")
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

fn kind_style(k: Kind, watched: bool, theme: &Theme) -> Style {
    if watched {
        return Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD);
    }
    match k {
        Kind::Sound => theme.dim_style(),
        Kind::Amd => theme.text_style().add_modifier(Modifier::BOLD),
        _ => theme.text_style(),
    }
}

/// `10 194.0` (kHz with a thin thousands gap, as the mockup).
fn khz_text(khz: f64) -> String {
    let whole = khz.trunc() as u64;
    let tenth = ((khz - khz.trunc()) * 10.0).round() as u64;
    if whole >= 1000 {
        format!("{} {:03}.{tenth}", whole / 1000, whole % 1000)
    } else {
        format!("{whole}.{tenth}")
    }
}

/// Draw the ALE view into `area`.
pub fn render_ale_view(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    hits.push(area, HitTarget::AleView);
    let Some(svc) = state.ale.as_ref() else {
        return;
    };
    let l = layout_for(area, state);
    render_menu_bar(frame, l.menu, state, theme, hits);
    render_status(frame, l.status, state, svc, theme);
    render_channels(frame, l.channels, state, svc, theme);
    render_tabs(frame, l.tabs, svc, theme, hits);
    if let Some(a) = svc.alert() {
        let text = format!(" {}  [a: acknowledge] ", a.summary);
        frame.render_widget(
            Paragraph::new(cell(&text, l.banner.width as usize)).style(
                Style::default()
                    .fg(Color::Black)
                    .bg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            l.banner,
        );
        hits.push(l.banner, HitTarget::AleBanner);
    }
    match svc.tab {
        Tab::Calls => render_calls(frame, l.list, state, svc, theme, hits),
        Tab::Stations => render_stations(frame, l.list, state, svc, theme, hits),
        Tab::Networks => render_networks(frame, l.list, state, svc, theme, hits),
        Tab::Channels => render_channel_view(frame, l.list, state, svc, theme, hits),
        Tab::Regulars => render_regulars(frame, l.list, state, svc, theme, hits),
    }
    if !l.detail.is_empty() {
        render_detail(frame, l.detail, state, theme, hits);
    }
    render_fkeys(frame, l.fkeys, state, theme, hits);
    if let Some((top, item)) = state.ale_ui.menu {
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
        let open = state.ale_ui.menu.is_some_and(|(top, _)| top == i);
        let style = if open {
            Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
        } else {
            theme.text_style()
        };
        hits.push(
            Rect::new(x, r.y, w.min((r.x + r.width).saturating_sub(x)), 1),
            HitTarget::AleMenuTitle(i),
        );
        spans.push(Span::styled(t, style));
        x += w;
        if x >= r.x + r.width {
            break;
        }
    }
    let used = (x - r.x) as usize;
    let right = match &state.ale_ui.notice {
        Some((n, _)) => n.clone(),
        None => "F9 menu".to_string(),
    };
    let room = (r.width as usize).saturating_sub(used + 1);
    let right: String = right.chars().take(room).collect();
    let pad = (r.width as usize).saturating_sub(used + right.chars().count());
    spans.push(Span::raw(" ".repeat(pad)));
    let style = if state.ale_ui.notice.is_some() {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        theme.dim_style()
    };
    spans.push(Span::styled(right, style));
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

fn render_status(frame: &mut Frame, r: Rect, state: &AppState, svc: &AleService, theme: &Theme) {
    if r.is_empty() {
        return;
    }
    let live = state.run == RunState::Running;
    let mode = if live {
        Span::styled(
            " Running ",
            Style::default()
                .fg(Color::White)
                .bg(Color::Red)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(" Stopped ", theme.text_style().add_modifier(Modifier::BOLD))
    };
    let (calls, _, amd) = svc.counts();
    let busy = svc.channels().filter(|c| live && c.busy.is_some()).count();
    let mut text = format!(
        " calls: {calls}  channels: {} in span ({busy} busy)  stations: {}  AMD: {amd}  [{}] soundings",
        svc.channel_count(),
        svc.stations().len(),
        if svc.prefs().soundings { 'x' } else { ' ' },
    );
    if let Some(k) = svc.kind_filter() {
        text.push_str(&format!("  [{}]", k.name()));
    }
    if svc.amd_only() {
        text.push_str("  [AMD only]");
    }
    if svc.watched_only() {
        text.push_str("  [watched only]");
    }
    if !svc.is_today() {
        text.push_str(&format!("  day {}", svc.day()));
    }
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            mode,
            Span::styled(
                cell(&text, (r.width as usize).saturating_sub(9)),
                theme.text_style(),
            ),
        ])),
        r,
    );
}

fn last_time(t: Option<i64>, state: &AppState) -> String {
    t.map(|t| {
        crate::dsc::time::local_time(t, state.utc_offset_min * 60)
            .chars()
            .take(5)
            .collect()
    })
    .unwrap_or_default()
}

fn render_channels(frame: &mut Frame, r: Rect, state: &AppState, svc: &AleService, theme: &Theme) {
    if r.height < 3 {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(false));
    let inner = block.inner(r);
    let live = state.run == RunState::Running;
    let mut chans: Vec<&ChannelInfo> = svc.channels().collect();
    // busy first, then the busiest
    chans.sort_by(|a, b| {
        (live && b.busy.is_some())
            .cmp(&(live && a.busy.is_some()))
            .then(b.calls.cmp(&a.calls))
            .then(
                a.channel
                    .map_or(0.0, |c| c.khz)
                    .total_cmp(&b.channel.map_or(0.0, |c| c.khz)),
            )
    });
    let rows = inner.height.saturating_sub(1) as usize;
    let shown = (rows * 2).min(chans.len());
    let hidden = chans.len() - shown;
    let block = if hidden > 0 {
        block.title_bottom(format!(" … {hidden} more channels "))
    } else {
        block
    };
    frame.render_widget(block, r);
    if inner.is_empty() {
        return;
    }
    let w = inner.width as usize;
    let half = w / 2;
    let net_w = half.saturating_sub(7 + 9 + 9 + 5 + 6 + 5).max(4);
    let col = |s: [&str; 6]| {
        format!(
            "{} {} {} {} {} {}",
            cell(s[0], 7),
            rcell(s[1], 9),
            cell(s[2], net_w),
            cell(s[3], 9),
            rcell(s[4], 5),
            cell(s[5], 5)
        )
    };
    let head = col(["VFO", "kHz", "Network", "State", "Calls", "Last"]);
    let mut lines = vec![Line::from(Span::styled(
        cell(&format!("{}{}", cell(&head, half), head), w),
        header_style(theme),
    ))];
    if chans.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no channels in span: switch networks on (Networks view) or widen the span)",
            theme.dim_style(),
        )));
    }
    for rw in 0..rows.min(shown.div_ceil(2)) {
        let mut spans = Vec::new();
        for c in 0..2 {
            let Some(info) = chans.get(rw * 2 + c) else {
                continue;
            };
            let busy = info.busy.filter(|_| live);
            let st = busy.map_or("idle".to_string(), |k| format!("▶ {}", k.name()));
            let khz = info.channel.map_or(String::new(), |c| {
                format!("{}{}", khz_text(c.khz), if c.lsb { "L" } else { "" })
            });
            let net = if info.net.is_empty() {
                "-"
            } else {
                info.net.as_str()
            };
            let text = col([
                &info.vfo,
                &khz,
                net,
                &st,
                &info.calls.to_string(),
                &last_time(info.last, state),
            ]);
            let style = if busy.is_some() {
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD)
            } else if info.calls > 0 {
                theme.text_style()
            } else {
                theme.dim_style()
            };
            spans.push(Span::styled(cell(&text, half), style));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_tabs(frame: &mut Frame, r: Rect, svc: &AleService, theme: &Theme, hits: &mut HitMap) {
    if r.is_empty() {
        return;
    }
    let tabs = [
        (Tab::Calls, "Calls".to_string()),
        (
            Tab::Stations,
            format!("Stations ({})", svc.stations().len()),
        ),
        (
            Tab::Networks,
            format!("Networks ({})", svc.lists().nets.len()),
        ),
        (Tab::Channels, format!("Channels ({})", svc.channel_count())),
        (Tab::Regulars, "Regulars".to_string()),
    ];
    let mut spans = vec![Span::raw(" ")];
    let mut x = r.x + 1;
    for (i, (t, label)) in tabs.iter().enumerate() {
        let text = if *t == svc.tab {
            format!("[{label}]")
        } else {
            format!(" {label} ")
        };
        let w = text.chars().count() as u16;
        let style = if *t == svc.tab {
            theme.text_style().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.accent)
        };
        if x < r.x + r.width {
            hits.push(
                Rect::new(x, r.y, w.min(r.x + r.width - x), 1),
                HitTarget::AleTab(i as u8),
            );
        }
        spans.push(Span::styled(text, style));
        spans.push(Span::raw("  "));
        x += w + 2;
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

fn list_block<'a>(title: String, hint: &'a str, focused: bool, theme: &Theme) -> Block<'a> {
    let b = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(title);
    if hint.is_empty() {
        b
    } else {
        b.title_bottom(Line::from(Span::styled(hint, theme.dim_style())))
    }
}

fn list_focused(state: &AppState) -> bool {
    state.nav.focus == Focus::WorkArea && state.ale_ui.part == AlePart::List
}

/// Draw the lines of a list: a header and the rows from the list's top,
/// each with its hit and the selected one marked.
#[allow(clippy::too_many_arguments)]
fn draw_rows(
    frame: &mut Frame,
    inner: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
    head: String,
    rows: Vec<(String, Style)>,
    sel: Option<usize>,
    empty: &str,
) {
    hits.push(inner, HitTarget::AleList);
    let w = inner.width as usize;
    let n = rows.len();
    let room = inner.height.saturating_sub(1) as usize;
    let top = state.ale_ui.list_top.min(n.saturating_sub(room));
    let mut lines = vec![Line::from(Span::styled(
        cell(&head, w),
        header_style(theme),
    ))];
    for (i, (text, style)) in rows.into_iter().enumerate().skip(top).take(room) {
        let style = if Some(i) == sel {
            selected_style(theme, list_focused(state), style)
        } else {
            style
        };
        hits.push(
            Rect::new(inner.x, inner.y + 1 + (i - top) as u16, inner.width, 1),
            HitTarget::AleRow(i),
        );
        lines.push(Line::from(Span::styled(cell(&text, w), style)));
    }
    if n == 0 {
        lines.push(Line::from(Span::styled(
            empty.to_string(),
            theme.dim_style(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_calls(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    svc: &AleService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    if r.height < 3 {
        return;
    }
    let rows_n = r.height.saturating_sub(3) as usize;
    let n = svc.len();
    let pages = n.div_ceil(rows_n.max(1)).max(1);
    let sel = svc.selected_row();
    let page = sel.map_or(pages, |s| s / rows_n.max(1) + 1);
    let mut title = format!(
        " Calls: {n}  Pages: {page} of {pages}  File: {} ",
        svc.day()
    );
    if !svc.query().is_empty() {
        title.push_str(&format!("[/{}] ", svc.query()));
    }
    if !svc.follow() {
        title.push_str("[Hold] ");
    }
    let block = list_block(title, "", list_focused(state), theme);
    let inner = block.inner(r);
    frame.render_widget(block, r);
    let w = inner.width as usize;
    let to_w = 9;
    let fixed = 9 + 9 + 6 + 9 + to_w + 6 + 6;
    let net_w = w.saturating_sub(fixed).clamp(6, 12);
    let rest = w.saturating_sub(fixed + net_w);
    let row = |t: [&str; 8]| {
        format!(
            "{} {} {} {} {} {} {} {}",
            cell(t[0], 8),
            rcell(t[1], 8),
            cell(t[2], 5),
            cell(t[3], 8),
            cell(t[4], to_w),
            cell(t[5], net_w),
            rcell(t[6], 5),
            cell(t[7], rest)
        )
    };
    let head = row(["TIME", "kHz", "KIND", "FROM", "TO", "NET", "KM", "TEXT"]);
    let rows = (0..n)
        .filter_map(|i| svc.row(i))
        .map(|e| {
            let r = &e.rec;
            let to = match r.to.len() {
                0 => String::new(),
                1 => format!("→{}", r.to[0]),
                k => format!("→{} +{}", r.to[0], k - 1),
            };
            let text = r
                .amd
                .first()
                .cloned()
                .or_else(|| r.dtm.clone())
                .or_else(|| {
                    r.lqa
                        .map(|q| format!("SINAD {}", q.sinad.map_or("-".into(), |s| s.to_string())))
                })
                .unwrap_or_default();
            let mark = if e.watched { "★" } else { "" };
            (
                row([
                    &format!("{mark}{}", crate::dsc::time::local_time(r.utc, e.off)),
                    &format!("{:.1}", r.khz),
                    r.kind.name(),
                    &r.from,
                    &to,
                    &net_text(r.from_st.as_ref()),
                    &km_text(r.from_st.as_ref()),
                    &text,
                ]),
                kind_style(r.kind, e.watched, theme),
            )
        })
        .collect();
    let empty = if svc.total() > 0 {
        "(all calls filtered: Esc clears the filters, o shows soundings)"
    } else {
        "(no calls on this day yet)"
    };
    draw_rows(frame, inner, state, theme, hits, head, rows, sel, empty);
}

fn render_stations(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    svc: &AleService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    if r.height < 3 {
        return;
    }
    let st = svc.stations();
    let block = list_block(
        format!(" Stations: {} ", st.len()),
        " Enter: their calls  F4: watch  +: add to my list ",
        list_focused(state),
        theme,
    );
    let inner = block.inner(r);
    frame.render_widget(block, r);
    let w = inner.width as usize;
    let who_w = w.saturating_sub(2 + 10 + 11 + 6 + 6 + 9 + 4 + 4 + 8).max(8);
    let row = |t: [&str; 9]| {
        format!(
            "{}{} {} {} {} {} {} {} {}",
            cell(t[0], 2),
            cell(t[1], 10),
            cell(t[2], 10),
            cell(t[3], who_w),
            rcell(t[4], 6),
            rcell(t[5], 5),
            cell(&format!(" {}", t[6]), 9),
            rcell(t[7], 3),
            rcell(t[8], 4)
        )
    };
    let head = row([
        "",
        "ADDRESS",
        "NETWORK",
        "WHO / WHERE",
        "KM",
        "HEARD",
        "LAST",
        "CH",
        "SNR",
    ]);
    let rows = st
        .iter()
        .map(|s| {
            (
                row([
                    if s.watched { "★" } else { "" },
                    &s.address,
                    &net_text(s.st.as_ref()),
                    &who_text(s.st.as_ref()),
                    &km_text(s.st.as_ref()),
                    &s.heard.to_string(),
                    &crate::dsc::time::local_time(s.last, s.last_off),
                    &s.channels.len().to_string(),
                    &format!("{:.0}", s.snr_db),
                ]),
                if s.watched {
                    kind_style(Kind::Call, true, theme)
                } else {
                    theme.text_style()
                },
            )
        })
        .collect();
    draw_rows(
        frame,
        inner,
        state,
        theme,
        hits,
        head,
        rows,
        Some(svc.st_sel),
        "(no station heard on this day yet)",
    );
}

fn render_networks(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    svc: &AleService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    if r.height < 4 {
        return;
    }
    let nets = svc.networks();
    let footer = format!(
        " Lists: {}  ({}{}) ",
        svc.dir().join("lists").display(),
        svc.lists_date()
            .map_or("the built-in seed".to_string(), |d| format!("updated {d}")),
        if svc.updating() {
            ", updating..."
        } else {
            ", u: [Update] from the web"
        }
    );
    let block = list_block(
        format!(" Networks: {}  (Enter / Space: on or off) ", nets.len()),
        "",
        list_focused(state),
        theme,
    )
    .title_bottom(Line::from(Span::styled(footer, theme.dim_style())));
    let inner = block.inner(r);
    frame.render_widget(block, r);
    let w = inner.width as usize;
    let what_w = w.saturating_sub(4 + 15 + 9 + 8 + 6 + 9 + 6).max(8);
    let row = |t: [&str; 7]| {
        format!(
            "{} {} {} {} {} {} {}",
            cell(t[0], 3),
            cell(t[1], 14),
            cell(t[2], what_w),
            rcell(t[3], 8),
            rcell(t[4], 7),
            rcell(t[5], 5),
            cell(&format!(" {}", t[6]), 8)
        )
    };
    let head = row([
        "ON", "NETWORK", "WHAT", "CHANNELS", "IN SPAN", "HEARD", "LAST",
    ]);
    let rows = nets
        .iter()
        .map(|n| {
            let unknown = n.name == "Unknown";
            (
                row([
                    if unknown {
                        "   "
                    } else if n.on {
                        "[x]"
                    } else {
                        "[ ]"
                    },
                    if n.name == "Own" { "(own)" } else { &n.name },
                    &n.what,
                    &if unknown {
                        "-".into()
                    } else {
                        n.channels.to_string()
                    },
                    &if unknown {
                        "-".into()
                    } else {
                        n.in_span.to_string()
                    },
                    &n.heard.to_string(),
                    &n.last.map_or("--".into(), |t| last_time(Some(t), state)),
                ]),
                if n.on {
                    theme.text_style()
                } else {
                    theme.dim_style()
                },
            )
        })
        .collect();
    draw_rows(
        frame,
        inner,
        state,
        theme,
        hits,
        head,
        rows,
        Some(svc.net_sel),
        "(no lists)",
    );
}

fn render_channel_view(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    svc: &AleService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    if r.height < 3 {
        return;
    }
    let block = list_block(
        format!(
            " Channels: {}  (calls by hour today, local time) ",
            svc.channel_count()
        ),
        "",
        list_focused(state),
        theme,
    );
    let inner = block.inner(r);
    frame.render_widget(block, r);
    let row = |t: [&str; 6]| {
        format!(
            "{} {} {} {} {} {}",
            cell(t[0], 7),
            rcell(t[1], 10),
            cell(t[2], 10),
            rcell(t[3], 5),
            cell(t[4], 6),
            t[5]
        )
    };
    let head = row([
        "VFO",
        "kHz",
        "NETWORK",
        "CALLS",
        "LEVEL",
        "000000000011111111112222",
    ]);
    let head = format!(
        "{head}\n{}",
        row(["", "", "", "", "", "012345678901234567890123"])
    );
    let bar = |h: &[u32; 24]| -> String {
        h.iter()
            .map(|&n| match n {
                0 => '·',
                1 => '▁',
                2..=3 => '▃',
                4..=7 => '▅',
                _ => '█',
            })
            .collect()
    };
    let rows = svc
        .channels()
        .map(|c| {
            (
                row([
                    &c.vfo,
                    &c.channel.map_or(String::new(), |ch| {
                        format!("{}{}", khz_text(ch.khz), if ch.lsb { "L" } else { "" })
                    }),
                    if c.net.is_empty() { "-" } else { &c.net },
                    &c.calls.to_string(),
                    &format!("{:.0}", c.level_db),
                    &bar(&c.hours),
                ]),
                if c.calls > 0 {
                    theme.text_style()
                } else {
                    theme.dim_style()
                },
            )
        })
        .collect();
    let head = head.lines().next().unwrap_or_default().to_string();
    draw_rows(
        frame,
        inner,
        state,
        theme,
        hits,
        head,
        rows,
        Some(svc.ch_sel),
        "(no channels in span)",
    );
}

fn render_regulars(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    svc: &AleService,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let watched = |g: &crate::regulars::Regular| svc.prefs().watched(g.id());
    let cols = crate::ui::regulars_view::Columns {
        id_head: "ADDRESS",
        id_w: 10,
        what: "stations",
        who: &crate::ale_app::regular_who,
        watched: &watched,
        hint: " Enter: calls  F4: watch  s: sort  n: new/gone  p: period  r: calls ",
    };
    crate::ui::regulars_view::render_list(
        frame,
        r,
        svc.regulars(),
        &cols,
        svc.tz(),
        state.ale_ui.list_top,
        list_focused(state),
        theme,
        hits,
        HitTarget::AleList,
        HitTarget::AleRow,
    );
}

fn render_detail(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    let focused = state.nav.focus == Focus::WorkArea && state.ale_ui.part == AlePart::Detail;
    let regular = state.ale.as_ref().is_some_and(|s| s.tab == Tab::Regulars);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(if regular {
            " Regular details "
        } else {
            " Call details "
        });
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(r, HitTarget::AleDetail);
    if inner.is_empty() {
        return;
    }
    let all = detail_lines(state, inner.width as usize);
    let rows = inner.height as usize;
    let top = state
        .ale_ui
        .detail_scroll
        .min(all.len().saturating_sub(rows));
    let lines: Vec<Line> = all
        .iter()
        .skip(top)
        .take(rows)
        .map(|(l, first)| {
            let style = if *first {
                theme.text_style().add_modifier(Modifier::BOLD)
            } else {
                theme.text_style()
            };
            Line::from(Span::styled(l.clone(), style))
        })
        .collect();
    if lines.is_empty() {
        frame.render_widget(
            Paragraph::new("(no call selected)").style(theme.dim_style()),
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

fn fkey_text(cmd: AleCmd, state: &AppState) -> String {
    match cmd {
        AleCmd::Follow => {
            if state.ale_toggle_state(AleCmd::Follow).unwrap_or(true) {
                "Follow".into()
            } else {
                "Hold".into()
            }
        }
        c => crate::ale_app::fkey_label(c).into(),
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
        hits.push(Rect::new(x, r.y, w, 1), HitTarget::AleFKey(*k));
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
            let state_txt = match state.ale_toggle_state(it.cmd) {
                Some(true) => "On",
                Some(false) => "Off",
                None => "",
            };
            let right = format!("{} {state_txt}", it.key);
            format!("{:<30}{:>9}", it.label, right.trim())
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
    hits.push(r, HitTarget::AleMenuFrame);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .take(inner.height as usize)
        .map(|(i, t)| {
            hits.push(
                Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
                HitTarget::AleMenuItem(top, i),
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
    fn khz_has_a_thousands_gap() {
        assert_eq!(khz_text(10194.0), "10 194.0");
        assert_eq!(khz_text(9106.0), "9 106.0");
        assert_eq!(khz_text(475.5), "475.5");
    }

    #[test]
    fn wrapping_indents_the_rest() {
        let w = wrap("Text     : QRV 0900 SKED OK AND MORE WORDS HERE", 20, 11);
        assert!(w.len() > 1 && w[1].starts_with("          "), "{w:?}");
        assert_eq!(wrap("", 20, 4), [""]);
    }
}
