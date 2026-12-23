//! A plugin type's Work Area view (0.6.2-b, spec 47.8): drawn by ShellSDR
//! from the view model the plugin's service gives. The menu bar (F9, the
//! plugin's menus and ShellSDR's Filter menu), the status line, the tabs,
//! the banner, the list (a `records` tab: ShellSDR's list of the type's
//! day file) with the detail beside or below, and the function-key bar.
//! Table, channels, picture and plot tabs come with 0.6.3-b.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use serde_json::Value;
use shellsdr_plugin::TabKind;
use shellsdr_plugin::view::Level as BannerLevel;

use crate::app::AppState;
use crate::plugin_app::{PluginPart, field_text};
use crate::ui::ale_view::wrap;
use crate::ui::hfdl_view::HfdlLayout;
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::nav::Focus;
use crate::ui::theme::Theme;

/// The layout: as HFDL's, without the channels box.
pub fn layout_for(area: Rect, state: &AppState) -> HfdlLayout {
    let banner = state.plugin_view().is_some_and(|v| v.banner.is_some());
    let open = state.plugin_svc().is_some_and(|p| p.ui.detail_open);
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
    let mut take = |h: u16| {
        let h = h.min(end.saturating_sub(y));
        let r = row(y, h);
        y += h;
        r
    };
    let status = take(1);
    let tabs = take(1);
    let banner = if banner { take(1) } else { Rect::default() };
    let body = take(u16::MAX);
    let (list, detail) = if !open || body.is_empty() {
        (body, Rect::default())
    } else if body.width as f32 > 2.2 * body.height as f32 {
        let lw = body.width * 3 / 5;
        (
            Rect::new(body.x, body.y, lw, body.height),
            Rect::new(body.x + lw, body.y, body.width - lw, body.height),
        )
    } else {
        let lh = body.height / 2;
        (
            Rect::new(body.x, body.y, body.width, lh),
            Rect::new(body.x, body.y + lh, body.width, body.height - lh),
        )
    };
    HfdlLayout {
        menu,
        status,
        channels: Rect::default(),
        tabs,
        banner,
        list,
        detail,
        fkeys,
    }
}

/// The detail's (label, value) fields: the plugin's own detail, else the
/// selected record's declared fields (all of them when none are declared).
pub fn detail_fields(state: &AppState) -> Option<(String, Vec<(String, String)>)> {
    let view = state.plugin_view()?;
    if let Some(d) = &view.detail {
        return Some((d.title.clone(), d.lines.clone()));
    }
    if !state.plugin_on_records() {
        return None;
    }
    let rec = state.plugin_selected()?;
    let off = offset_of(rec);
    let fields: Vec<(String, String)> = match state.plugin_layout() {
        Some(l) if !l.detail.is_empty() => l
            .detail
            .iter()
            .map(|(f, label)| (label.clone(), field_text(rec, f, off)))
            .filter(|(_, v)| !v.is_empty())
            .collect(),
        _ => rec
            .as_object()
            .map(|o| {
                o.keys()
                    .filter(|k| !matches!(k.as_str(), "v" | "mode"))
                    .map(|k| (k.clone(), field_text(rec, k, off)))
                    .collect()
            })
            .unwrap_or_default(),
    };
    let title = format!(
        "{}  {}",
        crate::dsc::time::local_date(utc_of(rec), off),
        field_text(rec, "utc", off)
    );
    Some((title, fields))
}

fn utc_of(rec: &Value) -> i64 {
    rec.get("utc")
        .and_then(Value::as_str)
        .and_then(crate::dsc::time::parse_iso_utc)
        .unwrap_or(0)
}

fn offset_of(rec: &Value) -> i32 {
    let utc = utc_of(rec);
    crate::dsc::time::offset_at(&crate::dsc_app::local_tz(), utc)
}

/// The detail's lines wrapped to `width` (the title first).
pub fn detail_lines(state: &AppState, width: usize) -> Vec<(String, bool)> {
    let Some((title, fields)) = detail_fields(state) else {
        return Vec::new();
    };
    let label_w = fields
        .iter()
        .map(|(l, _)| l.chars().count())
        .max()
        .unwrap_or(0)
        .min(12);
    let mut out = vec![(title, true)];
    for (l, v) in &fields {
        let text = if l.is_empty() {
            format!("{:label_w$}   {v}", "")
        } else {
            format!("{l:label_w$} : {v}")
        };
        out.extend(
            wrap(&text, width, label_w + 3)
                .into_iter()
                .map(|x| (x, false)),
        );
    }
    out
}

fn cell(s: &str, w: usize) -> String {
    let mut out: String = s.chars().take(w).collect();
    let n = out.chars().count();
    out.extend(std::iter::repeat_n(' ', w - n));
    out
}

fn rcell(s: &str, w: usize) -> String {
    let s: String = s.chars().take(w).collect();
    format!("{s:>w$}")
}

pub fn render_plugin_view(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    hits.push(area, HitTarget::PluginView);
    let Some(p) = state.plugin_svc() else {
        return;
    };
    let l = layout_for(area, state);
    render_menu_bar(frame, l.menu, state, theme, hits);
    let view = p.svc.last_view();
    if let Some(why) = p.svc.failure() {
        frame.render_widget(
            Paragraph::new(cell(
                &format!(" plugin failed: {why}"),
                l.status.width as usize,
            ))
            .style(Style::default().fg(Color::Red)),
            l.status,
        );
    } else if let Some(v) = view {
        frame.render_widget(
            Paragraph::new(cell(&format!(" {}", v.status), l.status.width as usize))
                .style(theme.text_style()),
            l.status,
        );
    }
    render_tabs(frame, l.tabs, state, theme, hits);
    if let Some(b) = view.and_then(|v| v.banner.as_ref())
        && !l.banner.is_empty()
    {
        let style = match b.level {
            BannerLevel::Alert => Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
            BannerLevel::Info => Style::default().fg(theme.accent),
        };
        frame.render_widget(
            Paragraph::new(cell(&format!(" {} ", b.text), l.banner.width as usize)).style(style),
            l.banner,
        );
        hits.push(l.banner, HitTarget::PluginBanner);
    }
    let tab = state.plugin_tab();
    let kind = view
        .and_then(|v| v.tabs.iter().find(|t| Some(&t.id) == tab.as_ref()))
        .map(|t| &t.kind);
    match kind {
        Some(TabKind::Records) => render_records(frame, l.list, state, theme, hits),
        Some(TabKind::Text { lines }) => {
            crate::ui::plugin_tabs_view::render_text(frame, l.list, lines, state, theme, hits)
        }
        Some(TabKind::Table { columns, rows }) => crate::ui::plugin_tabs_view::render_table(
            frame, l.list, columns, rows, state, theme, hits,
        ),
        Some(TabKind::Channels) => {
            crate::ui::plugin_tabs_view::render_channels(frame, l.list, state, theme, hits)
        }
        Some(TabKind::Picture { picture }) => {
            crate::ui::plugin_tabs_view::render_picture(frame, l.list, picture, state, theme, hits)
        }
        Some(TabKind::Plot { .. }) => match state.plugin_shown() {
            crate::plugin_tabs::Shown::Plot(decl) => {
                crate::ui::plugin_tabs_view::render_plot(frame, l.list, &decl, state, theme, hits)
            }
            _ => {
                frame.render_widget(
                    Paragraph::new(" (the plot is not in the plugin's description)")
                        .style(theme.dim_style()),
                    l.list,
                );
            }
        },
        None => {
            frame.render_widget(
                Paragraph::new(if view.is_none() {
                    " (waiting for the plugin's view)"
                } else {
                    " (the plugin's view has no tabs)"
                })
                .style(theme.dim_style()),
                l.list,
            );
        }
    }
    if !l.detail.is_empty() {
        render_detail(frame, l.detail, state, theme, hits);
    }
    render_fkeys(frame, l.fkeys, state, theme, hits);
    if let Some((top, item)) = p.ui.menu {
        render_menu(frame, area, l.menu, top, item, state, theme, hits);
    }
}

fn render_menu_bar(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    if r.is_empty() {
        return;
    }
    let Some(p) = state.plugin_svc() else {
        return;
    };
    let mut spans = Vec::new();
    let mut x = r.x;
    for (i, m) in state.plugin_menus().iter().enumerate() {
        let t = format!(" {} ", m.title);
        let w = t.chars().count() as u16;
        let open = p.ui.menu.is_some_and(|(top, _)| top == i);
        let style = if open {
            Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
        } else {
            theme.text_style()
        };
        hits.push(
            Rect::new(x, r.y, w.min((r.x + r.width).saturating_sub(x)), 1),
            HitTarget::PluginMenuTitle(i),
        );
        spans.push(Span::styled(t, style));
        x += w;
        if x >= r.x + r.width {
            break;
        }
    }
    let used = (x.min(r.x + r.width) - r.x) as usize;
    let ty = state.plugin_active();
    let right = match &p.ui.notice {
        Some((n, _)) => n.clone(),
        None => {
            let mut s = String::new();
            if !p.ui.query.is_empty() {
                s.push_str(&format!("search \"{}\"  ", p.ui.query));
            }
            if let Some((f, v)) = &p.ui.filter {
                s.push_str(&format!("{f}={v}  "));
            }
            if !p.book.is_today() {
                s.push_str(&format!("{}  ", p.book.day()));
            }
            s.push_str(&format!(
                "{}  F9 menu",
                ty.map(|t| t.describe.name.as_str()).unwrap_or("")
            ));
            s
        }
    };
    let room = (r.width as usize).saturating_sub(used + 1);
    let right: String = right.chars().take(room).collect();
    let pad = (r.width as usize).saturating_sub(used + right.chars().count());
    spans.push(Span::raw(" ".repeat(pad)));
    let style = if p.ui.notice.is_some() {
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD)
    } else {
        theme.dim_style()
    };
    spans.push(Span::styled(right, style));
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

fn render_tabs(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    let Some(view) = state.plugin_view() else {
        return;
    };
    if r.is_empty() {
        return;
    }
    let shown = state.plugin_tab();
    let mut spans = vec![Span::raw(" ")];
    let mut x = r.x + 1;
    for (i, t) in view.tabs.iter().enumerate() {
        let on = Some(&t.id) == shown.as_ref();
        let label = if t.kind == TabKind::Records {
            format!("{} ({})", t.title, state.plugin_rows().len())
        } else {
            t.title.clone()
        };
        let text = if on {
            format!("[{label}]")
        } else {
            format!(" {label} ")
        };
        let w = text.chars().count() as u16;
        let style = if on {
            theme.text_style().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.accent)
        };
        if x < r.x + r.width {
            hits.push(
                Rect::new(x, r.y, w.min(r.x + r.width - x), 1),
                HitTarget::PluginTab(i as u8),
            );
        }
        spans.push(Span::styled(text, style));
        spans.push(Span::raw("  "));
        x = x.saturating_add(w + 2);
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), r);
}

fn list_focused(state: &AppState) -> bool {
    state.nav.focus == Focus::WorkArea
        && state
            .plugin_svc()
            .is_some_and(|p| p.ui.part == PluginPart::List)
}

fn list_block<'a>(title: String, state: &AppState, theme: &Theme) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(list_focused(state)))
        .title(title)
}

fn render_records(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    let Some(p) = state.plugin_svc() else {
        return;
    };
    let following = p.ui.sel.is_none();
    let title = format!(
        " {} {} ",
        if p.book.is_today() {
            "Today".to_string()
        } else {
            p.book.day().to_string()
        },
        if following { "(following)" } else { "(held)" }
    );
    let block = list_block(title, state, theme);
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(inner, HitTarget::PluginList);
    if inner.is_empty() {
        return;
    }
    let w = inner.width as usize;
    let cols = state
        .plugin_layout()
        .map(|l| l.columns.clone())
        .unwrap_or_else(|| {
            vec![
                shellsdr_plugin::Column::new("utc", "Time", 8),
                shellsdr_plugin::Column::new("mode", "Mode", 8),
            ]
        });
    let head: String = cols
        .iter()
        .map(|c| {
            let t = if c.right {
                rcell(&c.title, c.width as usize)
            } else {
                cell(&c.title, c.width as usize)
            };
            format!("{t} ")
        })
        .collect();
    let rows = state.plugin_rows();
    let n = rows.len();
    let room = inner.height.saturating_sub(1) as usize;
    let top = p.ui.list_top.min(n.saturating_sub(room));
    let sel = p.ui.sel.unwrap_or(n.saturating_sub(1));
    let mut lines = vec![Line::from(Span::styled(
        cell(&head, w),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    ))];
    for (i, idx) in rows.iter().enumerate().skip(top).take(room) {
        let Some(rec) = p.book.records.get(*idx) else {
            continue;
        };
        let off = offset_of(rec);
        let text: String = cols
            .iter()
            .map(|c| {
                let v = field_text(rec, &c.field, off);
                let t = if c.right {
                    rcell(&v, c.width as usize)
                } else {
                    cell(&v, c.width as usize)
                };
                format!("{t} ")
            })
            .collect();
        let base = if rec.get("watched").and_then(Value::as_bool) == Some(true) {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            theme.text_style()
        };
        let style = if i == sel {
            if list_focused(state) {
                Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
            } else {
                base.add_modifier(Modifier::REVERSED)
            }
        } else {
            base
        };
        hits.push(
            Rect::new(inner.x, inner.y + 1 + (i - top) as u16, inner.width, 1),
            HitTarget::PluginRow(i),
        );
        lines.push(Line::from(Span::styled(cell(&text, w), style)));
    }
    if n == 0 {
        let empty = if p.ui.query.is_empty() && p.ui.filter.is_none() {
            "(no records yet)"
        } else {
            "(nothing matches: Esc clears the search and the filter)"
        };
        lines.push(Line::from(Span::styled(empty, theme.dim_style())));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_detail(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    let focused = state.nav.focus == Focus::WorkArea
        && state
            .plugin_svc()
            .is_some_and(|p| p.ui.part == PluginPart::Detail);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(" Detail ");
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(r, HitTarget::PluginDetail);
    if inner.is_empty() {
        return;
    }
    let all = detail_lines(state, inner.width as usize);
    let rows = inner.height as usize;
    let scroll = state.plugin_svc().map_or(0, |p| p.ui.detail_scroll);
    let top = scroll.min(all.len().saturating_sub(rows));
    if all.is_empty() {
        frame.render_widget(
            Paragraph::new("(nothing selected)").style(theme.dim_style()),
            inner,
        );
        return;
    }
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
    frame.render_widget(Paragraph::new(lines), inner);
}

fn render_fkeys(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    if r.is_empty() {
        return;
    }
    let keys = state.plugin_fkeys();
    let n = keys.len().max(1) as u16;
    let cellw = (r.width / n).max(4);
    let following = state.plugin_svc().is_some_and(|p| p.ui.sel.is_none());
    let mut spans = Vec::new();
    let label_style = Style::default().fg(theme.editing_fg).bg(theme.editing_bg);
    for (i, (k, label, cmd)) in keys.iter().enumerate() {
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
        let label = if cmd == "follow" && !following {
            "Hold"
        } else {
            label.as_str()
        };
        spans.push(Span::styled(
            num,
            theme.text_style().add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(cell(label, room), label_style));
        hits.push(Rect::new(x, r.y, w, 1), HitTarget::PluginFKey(*k));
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
    let menus = state.plugin_menus();
    let Some(menu) = menus.get(top) else {
        return;
    };
    let x0 = bar.x
        + menus[..top]
            .iter()
            .map(|m| m.title.chars().count() as u16 + 2)
            .sum::<u16>();
    let rows: Vec<String> = menu
        .items
        .iter()
        .map(|it| {
            let on = match it.on {
                Some(true) => "On",
                Some(false) => "Off",
                None => "",
            };
            let right = format!("{} {on}", it.key);
            format!("{:<30}{:>9}", it.label, right.trim())
        })
        .collect();
    let w = (rows.iter().map(|r| r.chars().count()).max().unwrap_or(10) as u16 + 4).min(area.width);
    let h = (rows.len() as u16 + 2).min(area.height.saturating_sub(1));
    let x = x0.min(area.x + area.width - w);
    let r = Rect::new(x, bar.y + 1, w, h);
    frame.render_widget(Clear, r);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true));
    let inner = block.inner(r);
    frame.render_widget(block, r);
    hits.push(r, HitTarget::PluginMenuFrame);
    let lines: Vec<Line> = rows
        .iter()
        .enumerate()
        .take(inner.height as usize)
        .map(|(i, t)| {
            hits.push(
                Rect::new(inner.x, inner.y + i as u16, inner.width, 1),
                HitTarget::PluginMenuItem(top, i),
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
