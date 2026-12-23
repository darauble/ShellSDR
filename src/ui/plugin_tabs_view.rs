//! Drawing a plugin view's table, text, channels, picture and plot tabs
//! (0.6.3-b, spec 47.8-47.9).

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};
use shellsdr_plugin::{Column, Marker, PlotDecl, PlotSource, Rows};

use crate::app::AppState;
use crate::plugin_app::PluginPart;
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::nav::Focus;
use crate::ui::spectrum::{PLOT_LEFT_COLS, SpectrumView, plot_columns, render_spectrum};
use crate::ui::theme::Theme;
use crate::ui::waterfall::Waterfall;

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

fn focused(state: &AppState) -> bool {
    state.nav.focus == Focus::WorkArea
        && state
            .plugin_svc()
            .is_some_and(|p| p.ui.part == PluginPart::List)
}

fn boxed(frame: &mut Frame, r: Rect, title: String, state: &AppState, theme: &Theme) -> Rect {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused(state)))
        .title(title);
    let inner = block.inner(r);
    frame.render_widget(block, r);
    inner
}

fn head_line(cols: &[Column], w: usize, theme: &Theme) -> Line<'static> {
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
    Line::from(Span::styled(
        cell(&head, w),
        Style::default()
            .fg(theme.accent)
            .add_modifier(Modifier::BOLD),
    ))
}

fn row_text(cols: &[Column], cells: &[String]) -> String {
    cols.iter()
        .enumerate()
        .map(|(i, c)| {
            let v = cells.get(i).map_or("", String::as_str);
            let t = if c.right {
                rcell(v, c.width as usize)
            } else {
                cell(v, c.width as usize)
            };
            format!("{t} ")
        })
        .collect()
}

fn sel_style(state: &AppState, theme: &Theme) -> Style {
    if focused(state) {
        Style::default().fg(theme.editing_fg).bg(theme.editing_bg)
    } else {
        theme.text_style().add_modifier(Modifier::REVERSED)
    }
}

/// A table: the rows the plugin sent for the viewport, the cursor.
pub fn render_table(
    frame: &mut Frame,
    r: Rect,
    cols: &[Column],
    rows: &Rows,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let inner = boxed(frame, r, format!(" {} rows ", rows.total), state, theme);
    hits.push(inner, HitTarget::PluginList);
    if inner.is_empty() {
        return;
    }
    let w = inner.width as usize;
    let Some(p) = state.plugin_svc() else {
        return;
    };
    let room = inner.height.saturating_sub(1) as usize;
    let top = p.ui.list_top;
    let mut lines = vec![head_line(cols, w, theme)];
    for i in top..(top + room).min(rows.total) {
        let text = match i.checked_sub(rows.first).and_then(|j| rows.items.get(j)) {
            Some(row) => row_text(cols, &row.cells),
            None => "…".to_string(),
        };
        let style = if i == p.ui.row_sel {
            sel_style(state, theme)
        } else {
            theme.text_style()
        };
        hits.push(
            Rect::new(inner.x, inner.y + 1 + (i - top) as u16, inner.width, 1),
            HitTarget::PluginRow(i),
        );
        lines.push(Line::from(Span::styled(cell(&text, w), style)));
    }
    if rows.total == 0 {
        lines.push(Line::from(Span::styled("(no rows)", theme.dim_style())));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Text: the tail, or from the line the user scrolled to.
pub fn render_text(
    frame: &mut Frame,
    r: Rect,
    text: &[String],
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let top = state.plugin_svc().and_then(|p| p.ui.text_top);
    let title = if top.is_some() {
        " Text (held: End follows) "
    } else {
        " Text "
    };
    let inner = boxed(frame, r, title.into(), state, theme);
    hits.push(inner, HitTarget::PluginList);
    let rows = inner.height as usize;
    let from = top.unwrap_or(text.len().saturating_sub(rows));
    let lines: Vec<Line> = text
        .iter()
        .skip(from)
        .take(rows)
        .map(|l| {
            Line::from(Span::styled(
                cell(l, inner.width as usize),
                theme.text_style(),
            ))
        })
        .collect();
    frame.render_widget(Paragraph::new(lines), inner);
}

/// Every VFO's channels of the type, from the procs' status frames.
pub fn render_channels(
    frame: &mut Frame,
    r: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let chans = state.plugin_channels();
    let inner = boxed(
        frame,
        r,
        format!(" {} channels ", chans.len()),
        state,
        theme,
    );
    hits.push(inner, HitTarget::PluginList);
    if inner.is_empty() {
        return;
    }
    let cols = [
        Column::new("vfo", "VFO", 10),
        Column::new("ch", "Channel", 12),
        Column::new("khz", "kHz", 10).right(),
        Column::new("state", "State", 8),
        Column::new("level", "Level", 7).right(),
        Column::new("snr", "SNR", 6).right(),
    ];
    let w = inner.width as usize;
    let mut lines = vec![head_line(&cols, w, theme)];
    for (vfo, vfo_hz, c) in chans.iter().take(inner.height.saturating_sub(1) as usize) {
        let hz = if c.hz > 0.0 { c.hz } else { *vfo_hz };
        let name = if c.label.is_empty() { &c.key } else { &c.label };
        let cells = vec![
            vfo.clone(),
            name.clone(),
            format!("{:.1}", hz / 1000.0),
            c.state.clone(),
            format!("{:.0}", c.level_db),
            format!("{:.0}", c.snr_db),
        ];
        let style = match c.state.as_str() {
            "data" => theme.text_style().add_modifier(Modifier::BOLD),
            "idle" | "" => theme.dim_style(),
            _ => theme.text_style(),
        };
        lines.push(Line::from(Span::styled(
            cell(&row_text(&cols, &cells), w),
            style,
        )));
    }
    if chans.is_empty() {
        lines.push(Line::from(Span::styled(
            "(no channel states yet: the VFOs send them while running)",
            theme.dim_style(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), inner);
}

/// A picture as half blocks (two pixel rows a cell), fitted to the width,
/// the newest rows shown when it is taller.
pub fn render_picture(
    frame: &mut Frame,
    r: Rect,
    id: &str,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let pic = state.plugin_svc().and_then(|p| p.pictures.get(id));
    let title = match pic {
        Some(p) => {
            let mut t = format!(" {}  {}×{} ", p.title, p.width, p.height());
            if let Some(f) = p.saved.as_ref().and_then(|f| f.file_name()) {
                t.push_str(&format!("saved {} ", f.to_string_lossy()));
            } else if !p.done {
                t.push_str("(receiving) ");
            }
            if p.dropped {
                t.push_str("(too large: rows dropped) ");
            }
            t
        }
        None => " Picture ".into(),
    };
    let inner = boxed(frame, r, title, state, theme);
    hits.push(inner, HitTarget::PluginList);
    let Some(p) = pic.filter(|p| p.height() > 0) else {
        frame.render_widget(
            Paragraph::new("(no picture yet)").style(theme.dim_style()),
            inner,
        );
        return;
    };
    if inner.is_empty() {
        return;
    }
    if state.pixel_pictures {
        // a window paints the newest rows at its pixels, as the FAX view
        use crate::remote::picture::{MAX_PIXELS, Picture as Px, SLOT_PLUGIN, key_of};
        let (cw, ch) = match state.fax_ui.cell {
            (w, h) if w > 0 && h > 0 => (f64::from(w), f64::from(h)),
            _ => (8.0, 16.0),
        };
        let aspect = f64::from(inner.width) * cw / (f64::from(inner.height) * ch);
        let key = key_of((
            SLOT_PLUGIN,
            id,
            &p.title,
            p.width,
            p.data.len(),
            inner.width,
            inner.height,
        ));
        if let Some(px) = state.cached_picture(SLOT_PLUGIN, key, || {
            let (w, h, data) = p.tail_pixels(aspect, MAX_PIXELS);
            Some(if p.bpp == 3 {
                Px::rgb(SLOT_PLUGIN, key, w, h, data)
            } else {
                Px::grey(SLOT_PLUGIN, key, w, h, data)
            })
        }) {
            hits.picture(inner, true, px);
        }
    }
    let w = p.width as usize;
    let h = p.height();
    let cols = inner.width as usize;
    let scale = w.div_ceil(cols).max(1);
    let shown_w = w.div_ceil(scale);
    let shown_h = h / scale;
    let px_rows = inner.height as usize * 2;
    let start = shown_h.saturating_sub(px_rows);
    let buf = frame.buffer_mut();
    for cy in 0..inner.height as usize {
        for cx in 0..shown_w.min(cols) {
            let at = |row: usize| {
                let y = (start + row) * scale;
                (y < h).then(|| p.rgb(cx * scale, y))
            };
            let (Some(top), bottom) = (at(2 * cy), at(2 * cy + 1)) else {
                continue;
            };
            let (r1, g1, b1) = top;
            let mut style = Style::default().fg(Color::Rgb(r1, g1, b1));
            if let Some((r2, g2, b2)) = bottom {
                style = style.bg(Color::Rgb(r2, g2, b2));
            }
            buf[(inner.x + cx as u16, inner.y + cy as u16)]
                .set_symbol("▀")
                .set_style(style);
        }
    }
}

/// The plot area of a box's inner rect (right of the dB labels).
fn plot_rect(r: Rect) -> Rect {
    let cols = plot_columns(r.width) as u16;
    Rect {
        x: r.x + PLOT_LEFT_COLS.min(r.width),
        width: cols.min(r.width),
        ..r
    }
}

/// The markers along the plot's top row.
fn draw_markers(
    frame: &mut Frame,
    plot: Rect,
    axis: (f64, f64),
    markers: &[Marker],
    picked: Option<&str>,
    theme: &Theme,
) {
    let (left, span) = axis;
    if plot.is_empty() || span <= 0.0 {
        return;
    }
    let cols = plot.width as usize;
    let col_of = |x: f64| -> Option<u16> {
        let f = (x - left) / span;
        (0.0..=1.0)
            .contains(&f)
            .then(|| (f * (cols.max(2) - 1) as f64).round() as u16)
    };
    let buf = frame.buffer_mut();
    for m in markers {
        let on = picked == Some(m.id.as_str());
        let style = if on {
            Style::default()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        };
        if m.width > 0.0
            && let (Some(a), Some(b)) = (
                col_of((m.x - m.width / 2.0).max(left)),
                col_of((m.x + m.width / 2.0).min(left + span)),
            )
        {
            for c in a..=b {
                buf[(plot.x + c, plot.y)].set_symbol("─").set_style(style);
            }
        }
        let Some(c) = col_of(m.x) else {
            continue;
        };
        buf[(plot.x + c, plot.y)].set_symbol("▼").set_style(style);
        let label = if m.label.is_empty() { &m.id } else { &m.label };
        for (i, ch) in label.chars().enumerate() {
            let x = plot.x + c + 1 + i as u16;
            if x >= plot.x + plot.width {
                break;
            }
            buf[(x, plot.y)]
                .set_symbol(&ch.to_string())
                .set_style(theme.text_style().add_modifier(Modifier::BOLD));
        }
    }
}

/// A declared plot: a spectrum line over a waterfall, the markers on top.
pub fn render_plot(
    frame: &mut Frame,
    r: Rect,
    decl: &PlotDecl,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let title = if decl.title.is_empty() {
        format!(" {} ", decl.id)
    } else {
        format!(" {} ", decl.title)
    };
    let inner = boxed(frame, r, title, state, theme);
    if inner.height < 4 {
        return;
    }
    let spec_h = (inner.height * 2 / 5).max(2);
    let spec = Rect {
        height: spec_h,
        ..inner
    };
    let wf = Rect {
        y: inner.y + spec_h,
        height: inner.height - spec_h,
        ..inner
    };
    let axis = state.plugin_plot_axis(decl);
    let markers = state
        .plugin_view()
        .and_then(|v| v.markers.get(&decl.id).cloned())
        .unwrap_or_default();
    let picked = state.plugin_svc().and_then(|p| p.ui.marker_pick.clone());
    let note = |frame: &mut Frame, r: Rect, t: &str| {
        frame.render_widget(Paragraph::new(t.to_string()).style(theme.dim_style()), r);
    };

    let marker_row = match decl.source {
        PlotSource::Channel => {
            // the zoomed channel view, as a Voice VFO's (its click targets
            // come with it)
            crate::ui::vfo_view::render_channel(frame, spec, wf, state, theme, hits, false);
            let zr = Rect {
                y: spec.y + 1,
                height: spec.height.saturating_sub(1),
                ..spec
            };
            plot_rect(zr)
        }
        PlotSource::Audio => {
            let p = plot_rect(inner);
            if state.audio_history.is_empty() {
                note(frame, inner, "(no audio)");
            } else {
                Waterfall {
                    history: &state.audio_history,
                    range: &state.audio_range,
                    theme,
                    fit: true,
                    crop: None,
                }
                .render(p, frame.buffer_mut());
            }
            hits.push(
                p,
                HitTarget::PluginPlot {
                    x: p.x,
                    cols: p.width,
                },
            );
            p
        }
        PlotSource::Plugin => {
            let Some(rows) = state
                .plugin_plot_rows(&decl.id)
                .filter(|r| !r.last.is_empty())
            else {
                note(frame, inner, "(no rows yet)");
                return;
            };
            let (lo, hi) = decl.db.map_or((rows.range.min, rows.range.max), |[a, b]| {
                (f64::from(a), f64::from(b))
            });
            let view = SpectrumView {
                frame_db: &rows.last,
                center_hz: axis.0 + axis.1 / 2.0,
                span_hz: axis.1.max(1.0),
                dc_hz: f64::NAN,
                vfo_hz: f64::NAN,
                db_min: lo,
                db_max: hi,
                reserve: 0,
                vfos: Vec::new(),
                bookmarks: Vec::new(),
            };
            render_spectrum(&view, spec, theme, frame.buffer_mut());
            let range = crate::ui::spectrum::DbRange {
                min: lo,
                max: hi,
                auto: false,
            };
            let p = plot_rect(wf);
            Waterfall {
                history: &rows.history,
                range: &range,
                theme,
                fit: true,
                crop: None,
            }
            .render(p, frame.buffer_mut());
            let sp = plot_rect(spec);
            for t in [sp, p] {
                hits.push(
                    t,
                    HitTarget::PluginPlot {
                        x: t.x,
                        cols: t.width,
                    },
                );
            }
            sp
        }
    };
    draw_markers(frame, marker_row, axis, &markers, picked.as_deref(), theme);
}
