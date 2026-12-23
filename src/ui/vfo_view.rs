//! The Work Area's VFO view (spec 13.5): the active VFO's type-specific
//! view, next to (Split) or instead of (Tabs) the spectrum. Each type has its
//! own view, looked up by type id; the DSP seam does not depend on the UI.
//!
//! Voice: the zoomed channel (spectrum + waterfall of about +/-1.5 x the
//! bandwidth around the channel, filter edges drawn, the notches placed and
//! marked there, 0.4.14), the audio waterfall (0..4 kHz), a meters line, and
//! this session's recordings.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Widget};

use crate::app::AppState;
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::theme::Theme;

/// Upper edge of the audio waterfall (Hz).
pub const AUDIO_VIEW_HZ: f64 = 4_000.0;

/// Half the zoomed channel's span: 1.5 x the bandwidth, at most what the
/// channel IQ at `rate` holds.
pub fn zoom_half_span(bandwidth_hz: f64, rate: f64) -> f64 {
    let half = 1.5 * bandwidth_hz.max(1.0);
    if rate > 0.0 {
        half.min(rate / 2.0)
    } else {
        half
    }
}

/// The bins of a DC-centered `frame` (over `rate`) within +/-`half_span`.
pub fn crop_centered(frame: &[f32], rate: f64, half_span: f64) -> Vec<f32> {
    let n = frame.len();
    if n == 0 || rate <= 0.0 {
        return Vec::new();
    }
    let bin = rate / n as f64;
    let k = ((half_span / bin).floor() as usize).min(n / 2);
    let mid = n / 2;
    frame[mid.saturating_sub(k)..(mid + k + 1).min(n)].to_vec()
}

/// The bins of a DC-centered spectrum of real audio (over `rate`) from DC up
/// to `max_hz` (the upper half; the lower is its mirror).
pub fn audio_bins(frame: &[f32], rate: f64, max_hz: f64) -> Vec<f32> {
    let n = frame.len();
    if n == 0 || rate <= 0.0 {
        return Vec::new();
    }
    let k = ((max_hz / (rate / n as f64)).round() as usize).min(n / 2 - 1);
    frame[n / 2..=n / 2 + k].to_vec()
}

/// Signal-to-noise estimate from a cropped channel spectrum spanning
/// `2 * half_span`: the mean power inside the passband (+/-bw/2 around the
/// center) over the median outside it, in dB. None when either side is
/// missing.
pub fn snr_db(cropped: &[f32], half_span: f64, bandwidth_hz: f64) -> Option<f32> {
    let n = cropped.len();
    if n < 3 || half_span <= 0.0 {
        return None;
    }
    let per_bin = 2.0 * half_span / (n - 1) as f64;
    let mid = (n - 1) as f64 / 2.0;
    let (mut inside, mut outside) = (Vec::new(), Vec::new());
    for (i, &db) in cropped.iter().enumerate() {
        let off = (i as f64 - mid) * per_bin;
        if off.abs() <= bandwidth_hz / 2.0 {
            inside.push(10f64.powf(db as f64 / 10.0));
        } else {
            outside.push(db);
        }
    }
    if inside.is_empty() || outside.is_empty() {
        return None;
    }
    let signal = 10.0 * (inside.iter().sum::<f64>() / inside.len() as f64).log10();
    outside.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let noise = outside[outside.len() / 2] as f64;
    Some((signal - noise) as f32)
}

/// Draw the active VFO's view in `area`.
pub fn render_vfo_view(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let v = state.radio.active();
    // DSC highlights its own focused box; the other views have none, so the
    // frame shows the Work Area focus.
    let focused = state.nav.focus == crate::ui::nav::Focus::WorkArea
        && v.type_def().is_some_and(|t| {
            ![
                crate::vfo::types::DSC,
                crate::vfo::types::HFDL,
                crate::vfo::types::ALE,
                crate::vfo::types::WSJT,
                crate::vfo::types::NAVTEX,
            ]
            .contains(&t.id())
                && crate::vfo::types::plugin::lookup(t.id()).is_none()
        });
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused))
        .title(format!("{}: {}", v.name, state.radio.type_label()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }
    match v.type_def() {
        Some(t) if t.id() == crate::vfo::types::VOICE => {
            render_voice_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::DSC => {
            crate::ui::dsc_view::render_dsc_view(frame, inner, state, theme, hits)
        }
        Some(t)
            if t.id() == crate::vfo::types::FAX
                && t.availability() == crate::vfo::types::Availability::Ok =>
        {
            crate::ui::fax_view::render_fax_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::HFDL => {
            crate::ui::hfdl_view::render_hfdl_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::ALE => {
            crate::ui::ale_view::render_ale_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::WSJT => {
            crate::ui::wsjt_view::render_wsjt_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::NAVTEX => {
            crate::ui::navtex_view::render_navtex_view(frame, inner, state, theme, hits)
        }
        Some(t)
            if t.id() == crate::vfo::types::DRM
                && t.availability() == crate::vfo::types::Availability::Ok =>
        {
            crate::ui::drm_view::render_drm_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::DIGITAL => {
            crate::ui::digital_view::render_digital_view(frame, inner, state, theme, hits)
        }
        Some(t) if t.id() == crate::vfo::types::RTTY => {
            crate::ui::rtty_view::render_rtty_view(frame, inner, state, theme, hits)
        }
        Some(t)
            if t.availability() == crate::vfo::types::Availability::Ok
                && crate::vfo::types::plugin::lookup(t.id()).is_some()
                && state.plugin_svc().is_some() =>
        {
            crate::ui::plugin_view::render_plugin_view(frame, inner, state, theme, hits)
        }
        Some(t)
            if t.availability() == crate::vfo::types::Availability::Ok
                && let Some(p) = crate::vfo::types::plugin::lookup(t.id()) =>
        {
            // a plugin type without a service (a demodulator)
            let file = p
                .file
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let text = format!("{} {} (plugin {file})", p.describe.name, p.describe.version);
            note(frame, inner, theme, &text)
        }
        Some(t) => {
            let text = match t.availability() {
                crate::vfo::types::Availability::Unavailable(why) => {
                    format!("{} is unavailable: {why}", v.vfo_type)
                }
                crate::vfo::types::Availability::Ok => format!("No view for {} yet", v.vfo_type),
            };
            note(frame, inner, theme, &text)
        }
        None => note(
            frame,
            inner,
            theme,
            &format!("{} is not in this build", v.vfo_type),
        ),
    }
}

pub fn note(frame: &mut Frame, inner: Rect, theme: &Theme, text: &str) {
    frame.render_widget(
        Paragraph::new(text.to_string())
            .style(theme.dim_style())
            .alignment(Alignment::Center),
        Rect::new(inner.x, inner.y + inner.height / 2, inner.width, 1),
    );
}

/// "1.5 kHz" / "800 Hz" for a span.
fn span_label(hz: f64) -> String {
    if hz >= 1_000.0 {
        format!("{:.1} kHz", hz / 1_000.0)
    } else {
        format!("{hz:.0} Hz")
    }
}

/// The Voice view: zoomed channel, audio waterfall, meters, recordings.
fn render_voice_view(
    frame: &mut Frame,
    inner: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    // WFM with RDS (0.6.7-b): smaller plots, the RDS lines and its log
    let rds = state.rds_on();
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints(if rds {
            vec![
                Constraint::Percentage(18),
                Constraint::Percentage(12),
                Constraint::Percentage(10),
                Constraint::Length(1),
                // the RDS lines under their rule, the log under its own,
                // the recordings, the function keys at the bottom as the
                // decoder views have them (0.6.10-b)
                Constraint::Length(4),
                Constraint::Min(5),
                Constraint::Length(4),
                Constraint::Length(1),
            ]
        } else {
            vec![
                Constraint::Percentage(30),
                Constraint::Percentage(25),
                Constraint::Percentage(20),
                Constraint::Length(1),
                Constraint::Min(3),
            ]
        })
        .split(inner);
    let running = state.run == crate::app::RunState::Running;
    let idle = |frame: &mut Frame, r: Rect| {
        let text = if running {
            "(waiting for signal)"
        } else {
            "(stopped)"
        };
        note(frame, r, theme, text);
    };

    render_channel(frame, rows[0], rows[1], state, theme, hits, true);
    let plot = |r: Rect| {
        let cols = crate::ui::spectrum::plot_columns(r.width) as u16;
        Rect {
            x: r.x + crate::ui::spectrum::PLOT_LEFT_COLS.min(r.width),
            width: cols.min(r.width),
            ..r
        }
    };

    // ── Audio waterfall ───────────────────────────────────────────────────
    let audio_block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false))
        .title(format!("Audio 0..{}", span_label(AUDIO_VIEW_HZ)));
    let ar = audio_block.inner(rows[2]);
    frame.render_widget(audio_block, rows[2]);
    if state.radio.has_audio() && !state.audio_history.is_empty() {
        let a = plot(ar);
        crate::ui::waterfall::Waterfall {
            history: &state.audio_history,
            range: &state.audio_range,
            theme,
            fit: true,
            crop: None,
        }
        .render(a, frame.buffer_mut());
        hits.overlays.push(crate::remote::wire::Overlay::Waterfall {
            rect: [a.x, a.y, a.width, a.height],
            center_hz: AUDIO_VIEW_HZ / 2.0,
            span_hz: AUDIO_VIEW_HZ,
            db_min: state.audio_range.min,
            db_max: state.audio_range.max,
            gradient: theme.waterfall.iter().map(|&(r, g, b)| [r, g, b]).collect(),
            stream: crate::remote::wire::STREAM_AUDIO,
            edges_hz: 0.0,
        });
    } else if !ar.is_empty() {
        idle(frame, ar);
    }

    // ── Meters ────────────────────────────────────────────────────────────
    frame.render_widget(
        Paragraph::new(meters_line(state)).style(theme.text_style()),
        rows[3],
    );

    if rds {
        let st = Block::default()
            .borders(Borders::TOP)
            .border_style(theme.border_style(false))
            .title("RDS");
        let status = st.inner(rows[4]);
        frame.render_widget(st, rows[4]);
        render_rds(frame, status, rows[5], state, theme, hits);
        rds_fkeys(frame, rows[7], state, theme, hits);
    }

    // ── Recordings ────────────────────────────────────────────────────────
    let rec_block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false))
        .title("Recordings (this session)");
    let rec_row = rows[if rds { 6 } else { rows.len() - 1 }];
    let rr = rec_block.inner(rec_row);
    frame.render_widget(rec_block, rec_row);
    frame.render_widget(Paragraph::new(recording_lines(state, theme, rr)), rr);
}

/// The RDS lines and the current frequency's log (0.6.7-b, spec 65.3).
fn render_rds(
    frame: &mut Frame,
    status: Rect,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    use ratatui::style::{Color, Modifier};
    let bold = Style::default()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    let mut lines: Vec<Line> = Vec::new();
    match state.rds_now() {
        Some(i) if i.pi.is_some() => {
            let name = state
                .rds
                .current()
                .and_then(|l| l.station_name())
                .unwrap_or_else(|| i.ps.trim().to_string());
            let mut head = format!(
                "  PI {:04X} · {}",
                i.pi.unwrap_or(0),
                crate::rds::pty_name(i.pty)
            );
            if !i.ptyn.is_empty() {
                head.push_str(&format!(" ({})", i.ptyn));
            }
            if i.tp {
                head.push_str(" · TP");
            }
            if i.ta {
                head.push_str(" · TA");
            }
            head.push_str(&format!("  RDS {:.0}%", 100.0 * i.quality));
            if !i.synced {
                head.push_str(" (lost)");
            }
            if let Some(d) = state.rds_clock_diff() {
                let m = (d as f64 / 60.0).round() as i64;
                head.push_str(&match m {
                    0 => "  clock in step".to_string(),
                    m => format!("  clock {m:+} min"),
                });
            }
            let ps_style = if i.pty == crate::rds::PTY_ALARM {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else {
                bold
            };
            lines.push(Line::from(vec![
                Span::styled(if name.is_empty() { "?".into() } else { name }, ps_style),
                Span::styled(head, theme.text_style()),
            ]));
            lines.push(Line::from(Span::styled(
                format!("RT {}", i.rt),
                theme.text_style(),
            )));
            // the song, then the alternative frequencies (each clickable)
            let mut spans = Vec::new();
            let mut col = status.x;
            if let Some((a, t)) = &i.song {
                let s = format!("♪ {a} — {t}  ");
                col += s.chars().count() as u16;
                spans.push(Span::styled(s, bold));
            }
            if !i.af.is_empty() {
                let here = state.radio.active().frequency_hz;
                spans.push(Span::styled("AF", theme.dim_style()));
                col += 2;
                for khz in &i.af {
                    let hz = u64::from(*khz) * 1000;
                    let heard = state
                        .rds
                        .log(hz)
                        .is_some_and(|l| i.pi.is_some_and(|pi| l.heard(pi)));
                    let label = format!(
                        " {:.1}{}",
                        f64::from(*khz) / 1000.0,
                        if heard && hz.abs_diff(here) > 25_000 {
                            "✓"
                        } else {
                            ""
                        }
                    );
                    let w = label.chars().count() as u16;
                    if col + w <= status.x + status.width {
                        hits.push(
                            Rect::new(col + 1, status.y + 2, w - 1, 1),
                            HitTarget::RdsAf(*khz),
                        );
                    }
                    col += w;
                    let style = if hz.abs_diff(here) <= 25_000 {
                        bold
                    } else {
                        theme.text_style()
                    };
                    spans.push(Span::styled(label, style));
                }
            }
            lines.push(Line::from(spans));
        }
        Some(i) if i.synced => lines.push(Line::from(Span::styled(
            "RDS: blocks received, no station yet",
            theme.dim_style(),
        ))),
        _ => lines.push(Line::from(Span::styled(
            "RDS: none received",
            theme.dim_style(),
        ))),
    }
    frame.render_widget(Paragraph::new(lines), status);

    // ── The log ───────────────────────────────────────────────────────────
    let freq = state.radio.active().frequency_hz;
    use crate::rds_regulars_app::RdsPane;
    if state.rds_ui.pane == RdsPane::Regulars {
        render_rds_regulars(frame, area, state, theme, hits);
        return;
    }
    let table = state.rds_ui.pane == RdsPane::Stations && state.fm_found.is_some();
    let mut title = if let Some(res) = state.fm_found.as_ref().filter(|_| table) {
        format!("FM stations {} (↑↓ select, Enter tune)", res.band)
    } else {
        format!(
            "RDS log {} (↑↓ scroll)",
            crate::rds::log::mhz(crate::rds::log::key_of(freq))
        )
    };
    if let Some(p) = state.fm_scan_progress() {
        title = p;
    } else if let Some((n, _)) = &state.rds_ui.notice {
        title = format!("RDS · {n}");
    }
    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false))
        .title(title);
    let r = block.inner(area);
    frame.render_widget(block, area);
    hits.push(r, HitTarget::RdsLog);
    if r.is_empty() {
        return;
    }
    if let Some(res) = state.fm_found.as_ref().filter(|_| table) {
        render_fm_table(
            frame,
            r,
            res,
            state.radio.active().frequency_hz,
            theme,
            hits,
        );
        return;
    }
    let all = state.rds_lines();
    if all.is_empty() {
        note(
            frame,
            r,
            theme,
            "(nothing received on this frequency yet; s scans the band)",
        );
        return;
    }
    let h = usize::from(r.height);
    let back = state.rds_ui.back.min(all.len().saturating_sub(h));
    let end = all.len() - back;
    let start = end.saturating_sub(h);
    let search = state.rds_ui.search.as_ref().map(|s| s.to_lowercase());
    let shown: Vec<Line> = all[start..end]
        .iter()
        .map(|l| {
            let mut style = if l.starts_with("==🔴") {
                Style::default().fg(Color::Red).add_modifier(Modifier::BOLD)
            } else if l.starts_with("==🟡") {
                Style::default().fg(Color::Yellow)
            } else if l.starts_with("# ") {
                bold
            } else if l.starts_with("## ") {
                theme.text_style().add_modifier(Modifier::BOLD)
            } else if l.starts_with('|') || l.starts_with('…') {
                theme.dim_style()
            } else {
                theme.text_style()
            };
            if search
                .as_ref()
                .is_some_and(|q| l.to_lowercase().contains(q.as_str()))
            {
                style = style.add_modifier(Modifier::REVERSED);
            }
            Line::from(Span::styled(l.clone(), style))
        })
        .collect();
    frame.render_widget(Paragraph::new(shown), r);
}

/// The RDS window's function keys in the row `r`, the view's bottom (6.1:
/// every action visible and clickable; as the decoder views' bars).
fn rds_fkeys(frame: &mut Frame, r: Rect, state: &AppState, theme: &Theme, hits: &mut HitMap) {
    use ratatui::style::Modifier;
    if r.is_empty() {
        return;
    }
    let keys = state.rds_fkeys();
    let y = r.y;
    let n = 8u16;
    let cellw = (r.width / n).max(4);
    let label_style = Style::default().fg(theme.editing_fg).bg(theme.editing_bg);
    let mut spans = Vec::new();
    for k in 1..=n {
        let x = r.x + (k - 1) * cellw;
        if x >= r.x + r.width {
            break;
        }
        let w = if k == n {
            r.x + r.width - x
        } else {
            cellw.min(r.x + r.width - x)
        };
        let num = k.to_string();
        let room = (w as usize).saturating_sub(num.len());
        let found = keys.iter().find(|f| u16::from(f.0) == k);
        let label = found.map_or("", |f| f.1);
        spans.push(Span::styled(
            num,
            theme.text_style().add_modifier(Modifier::BOLD),
        ));
        let mut text: String = label.chars().take(room).collect();
        text.extend(std::iter::repeat_n(' ', room - text.chars().count()));
        spans.push(Span::styled(text, label_style));
        if let Some(f) = found {
            hits.push(Rect::new(x, y, w, 1), HitTarget::RdsButton(f.2));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(r.x, y, r.width, 1),
    );
}

/// The FM Regulars (0.6.8-b, spec 65.8): the list, the detail of the
/// selected station below it when there is room.
fn render_rds_regulars(
    frame: &mut Frame,
    area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let detail = if area.height >= 14 {
        state.rds_regs_detail().unwrap_or_default()
    } else {
        Vec::new()
    };
    let dh = (detail.len() as u16).min(area.height / 2);
    let list = Rect::new(area.x, area.y, area.width, area.height - dh);
    let cols = crate::ui::regulars_view::Columns {
        id_head: "PI/MHZ",
        id_w: 11,
        what: "stations",
        who: &crate::rds_regulars_app::regular_who,
        watched: &|_| false,
        hint: " Enter tune ",
    };
    let top = state
        .rds_regs
        .selected_row()
        .unwrap_or(0)
        .saturating_sub(usize::from(list.height.saturating_sub(4)));
    crate::ui::regulars_view::render_list(
        frame,
        list,
        &state.rds_regs,
        &cols,
        &crate::dsc::time::TimeZone::system(),
        top,
        true,
        theme,
        hits,
        HitTarget::RdsLog,
        HitTarget::RdsRegRow,
    );
    if dh > 0 {
        let lines: Vec<Line> = detail
            .iter()
            .take(usize::from(dh))
            .map(|(k, v)| {
                Line::from(vec![
                    Span::styled(format!("{k:>9}: "), theme.dim_style()),
                    Span::styled(v.clone(), theme.text_style()),
                ])
            })
            .collect();
        frame.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x, area.y + area.height - dh, area.width, dh),
        );
    }
}

/// The FM scan's station table (0.6.8-b): the selected row reversed, the
/// tuned one bold.
fn render_fm_table(
    frame: &mut Frame,
    r: Rect,
    res: &crate::fm_scan_app::ScanResult,
    tuned: u64,
    theme: &Theme,
    hits: &mut HitMap,
) {
    use ratatui::style::Modifier;
    let mut lines = vec![Line::from(Span::styled(
        format!(
            "{:>7} {:<10} {:<4} {:<16} {:>4} {:>6} {:<2} RadioText",
            "MHz", "Station", "PI", "Type", "RDS", "Level", "St"
        ),
        theme.dim_style(),
    ))];
    if res.found.is_empty() {
        lines.push(Line::from(Span::styled(
            format!("(no station found yet in {})", res.band),
            theme.dim_style(),
        )));
    }
    let h = usize::from(r.height).saturating_sub(1).max(1);
    let first = res.sel.saturating_sub(h - 1);
    for (i, f) in res.found.iter().enumerate().skip(first).take(h) {
        let (pi, ty, q) = match f.pi {
            Some(pi) => (
                format!("{pi:04X}"),
                crate::rds::pty_name(f.pty).to_string(),
                format!("{:.0}%", 100.0 * f.quality),
            ),
            None => (String::new(), String::new(), "none".into()),
        };
        let text = format!(
            "{:>7} {:<10} {:<4} {:<16} {:>4} {:>+4.0}dB {:<2} {}",
            crate::rds::scan::mhz_short(f.freq_hz),
            f.name.chars().take(10).collect::<String>(),
            pi,
            ty.chars().take(16).collect::<String>(),
            q,
            f.level_db,
            if f.stereo { "st" } else { "" },
            f.rt
        );
        let mut style = theme.text_style();
        if f.freq_hz == tuned {
            style = style.add_modifier(Modifier::BOLD);
        }
        if i == res.sel {
            style = style.add_modifier(Modifier::REVERSED);
        }
        hits.push(
            Rect::new(r.x, r.y + lines.len() as u16, r.width, 1),
            HitTarget::RdsScanRow(i),
        );
        lines.push(Line::from(Span::styled(text, style)));
    }
    frame.render_widget(Paragraph::new(lines), r);
}

/// The channel view's title row with the Voice notches (0.4.14): the
/// span, the notch switch, and the selected notch (or how to add one).
fn render_channel_title(
    frame: &mut Frame,
    area: Rect,
    theme: &Theme,
    hits: &mut HitMap,
    title: String,
    (notches, selected, focused): (&crate::vfo::types::voice::Notches, Option<usize>, bool),
) {
    let title = format!("{title} ");
    let switch = if notches.on {
        "[Notch:ON]"
    } else {
        "[Notch:OFF]"
    };
    let switch_style = if notches.on {
        Style::default().fg(theme.accent)
    } else {
        theme.off_style()
    };
    let info = match selected.map(|i| (i, notches.list[i])) {
        Some((i, n)) => format!(
            " {}/{} {:+.0} Hz, {:.0} Hz wide ",
            i + 1,
            notches.list.len(),
            n.offset_hz,
            n.width_hz
        ),
        None if focused => " n: notch the strongest signal, or click the channel ".into(),
        None => " ".into(),
    };
    let tw = title.chars().count() as u16;
    let sw = switch.chars().count() as u16;
    let line = Line::from(vec![
        Span::styled(title, theme.border_style(false)),
        Span::styled(switch, switch_style),
        Span::styled(info, theme.dim_style()),
    ]);
    let r = Rect { height: 1, ..area };
    frame.render_widget(Paragraph::new(line), r);
    let sr = Rect::new(area.x + tw, area.y, sw, 1).intersection(r);
    hits.push(sr, HitTarget::NotchSwitch);
}

/// The notches over the channel plot's columns (`span` around the channel
/// centre, which is `center_offset` from the dial): `━` across each one's
/// width and `▼` at its centre; the selected one highlighted while the
/// view has the focus, all dim while switched off.
#[allow(clippy::too_many_arguments)]
fn draw_notch_marks(
    frame: &mut Frame,
    row: Rect,
    theme: &Theme,
    span: f64,
    center_offset: f64,
    notches: &crate::vfo::types::voice::Notches,
    selected: Option<usize>,
    focused: bool,
) {
    if row.is_empty() || span <= 0.0 {
        return;
    }
    let cols = usize::from(row.width);
    let col = |off: f64| crate::ui::spectrum::freq_to_col(off - center_offset, span, cols) as u16;
    for (i, n) in notches.list.iter().enumerate() {
        let lo = col(n.offset_hz - n.width_hz / 2.0);
        let hi = col(n.offset_hz + n.width_hz / 2.0);
        let mid = col(n.offset_hz);
        let style = if Some(i) == selected && focused {
            theme.field_style(true, false)
        } else if !notches.on {
            theme.dim_style()
        } else {
            Style::default().fg(theme.accent)
        };
        for c in lo..=hi {
            if let Some(cell) = frame.buffer_mut().cell_mut((row.x + c, row.y)) {
                cell.set_symbol(if c == mid { "▼" } else { "━" });
                cell.set_style(style);
            }
        }
    }
}

/// The zoomed channel (spectrum in `spec_area`, waterfall in `wf_area`) with
/// the filter edges: the Voice and DRM views. With `notches` (Voice,
/// 0.4.14) the title has the notch switch, a row above the waterfall marks
/// the notches, and a click places or selects one; it does not tune (only
/// the main spectrum and waterfall do).
pub fn render_channel(
    frame: &mut Frame,
    spec_area: Rect,
    wf_area: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
    notches: bool,
) {
    let v = state.radio.active();
    let running = state.run == crate::app::RunState::Running;
    let idle = |frame: &mut Frame, r: Rect| {
        let text = if running {
            "(waiting for signal)"
        } else {
            "(stopped)"
        };
        note(frame, r, theme, text);
    };
    // ── Zoomed channel: spectrum ──────────────────────────────────────────
    let center_offset = state.view.as_ref().map_or(0.0, |f| f.center_offset);
    let channel_center = v.frequency_hz as f64 + center_offset;
    let span = state.zoom_span_hz;
    // Before the first frame: the span the zoom will have (3 x bandwidth).
    let shown_span = if span > 0.0 {
        span
    } else {
        2.0 * zoom_half_span(v.bandwidth(), 0.0)
    };
    let title = format!("Channel {}", span_label(shown_span));
    let focused = state.nav.focus == crate::ui::nav::Focus::WorkArea;
    let (list, selected) = (state.notches(), state.notch_selected());
    let zoom_block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false));
    let zoom_block = if notches {
        zoom_block
    } else {
        zoom_block.title(title.clone())
    };
    let zr = zoom_block.inner(spec_area);
    frame.render_widget(zoom_block, spec_area);
    if notches {
        render_channel_title(
            frame,
            spec_area,
            theme,
            hits,
            title,
            (&list, selected, focused),
        );
    }
    let plot_cols = crate::ui::spectrum::plot_columns(zr.width) as u16;
    let plot = |r: Rect| Rect {
        x: r.x + crate::ui::spectrum::PLOT_LEFT_COLS.min(r.width),
        width: plot_cols.min(r.width),
        ..r
    };
    if state.zoom_db.is_empty() || span <= 0.0 {
        idle(frame, zr);
    } else {
        let view = crate::ui::spectrum::SpectrumView {
            frame_db: &state.zoom_db,
            center_hz: channel_center,
            span_hz: span,
            dc_hz: channel_center,
            vfo_hz: v.frequency_hz as f64,
            db_min: state.zoom_range.min,
            db_max: state.zoom_range.max,
            reserve: 0,
            vfos: Vec::new(),
            bookmarks: Vec::new(),
        };
        crate::ui::spectrum::render_spectrum(&view, zr, theme, frame.buffer_mut());
        let p = plot(zr);
        hits.overlays.push(crate::remote::wire::Overlay::Spectrum {
            rect: [p.x, zr.y, p.width, zr.height.saturating_sub(1)],
            center_hz: channel_center,
            span_hz: span,
            vfo_hz: v.frequency_hz as f64,
            db_min: state.zoom_range.min,
            db_max: state.zoom_range.max,
            trace: crate::ui::render::rgb(crate::ui::spectrum::trace_color(theme)),
            center: crate::ui::render::rgb(theme.dim),
            marker: crate::ui::render::rgb(theme.field_selected),
            stream: crate::remote::wire::STREAM_CHANNEL,
            edges_hz: v.bandwidth(),
            vfos: Vec::new(),
            bookmarks: Vec::new(),
            names: Vec::new(),
        });
        draw_filter_edges(
            frame,
            p,
            span,
            v.bandwidth(),
            theme,
            zr.height.saturating_sub(1),
        );
        hits.push(
            p,
            HitTarget::ZoomPlot {
                x: p.x,
                cols: p.width,
            },
        );
    }

    // ── Zoomed channel: waterfall (under the notch marks) ─────────────────
    let mut zw = plot(wf_area);
    if notches && zw.height >= 2 {
        let marks = Rect { height: 1, ..zw };
        draw_notch_marks(
            frame,
            marks,
            theme,
            shown_span,
            center_offset,
            &list,
            selected,
            focused,
        );
        if span > 0.0 {
            hits.push(
                marks,
                HitTarget::ZoomPlot {
                    x: marks.x,
                    cols: marks.width,
                },
            );
        }
        zw.y += 1;
        zw.height -= 1;
    }
    if !state.zoom_history.is_empty() {
        crate::ui::waterfall::Waterfall {
            history: &state.zoom_history,
            range: &state.zoom_range,
            theme,
            fit: true,
            crop: None,
        }
        .render(zw, frame.buffer_mut());
        draw_filter_edges(frame, zw, span, v.bandwidth(), theme, zw.height);
        hits.overlays.push(crate::remote::wire::Overlay::Waterfall {
            rect: [zw.x, zw.y, zw.width, zw.height],
            center_hz: channel_center,
            span_hz: span,
            db_min: state.zoom_range.min,
            db_max: state.zoom_range.max,
            gradient: theme.waterfall.iter().map(|&(r, g, b)| [r, g, b]).collect(),
            stream: crate::remote::wire::STREAM_CHANNEL,
            edges_hz: v.bandwidth(),
        });
        hits.push(
            zw,
            HitTarget::ZoomPlot {
                x: zw.x,
                cols: zw.width,
            },
        );
    }
}

/// The meters line: level, SNR, AGC gain (dashes while nothing is known).
pub fn meters_line(state: &AppState) -> String {
    let Some(f) = &state.view else {
        return "Level --  SNR --  AGC --".to_string();
    };
    let snr = snr_db(
        &state.zoom_db,
        state.zoom_span_hz / 2.0,
        state.radio.active().bandwidth(),
    )
    .map_or("--".to_string(), |s| format!("{s:.0} dB"));
    let agc = f
        .agc_gain_db
        .map_or("off".to_string(), |g| format!("{g:+.0} dB"));
    let mut line = format!("Level {:.0} dBFS  SNR {snr}  AGC {agc}", f.level_db);
    // WFM with Stereo on (0.6.6-b): whether the pilot is locked
    if let Some(p) = f.pilot {
        if p.locked {
            line.push_str(&format!("  Stereo ● pilot {:.0} dB", p.level_db));
        } else {
            line.push_str("  Stereo ○ no pilot: mono");
        }
    }
    line
}

/// The recordings list, newest first: the running one (accent), then this
/// session's finished ones, as many as fit.
pub fn recording_lines(state: &AppState, theme: &Theme, area: Rect) -> Vec<Line<'static>> {
    let row = |r: &crate::app::RecView| {
        let t = r.seconds as u64;
        let mut s = format!(
            "{:02}:{:02}:{:02} {:>9} {}",
            t / 3600,
            t / 60 % 60,
            t % 60,
            crate::ui::render::size_label(r.bytes),
            r.file
        );
        if r.dropped > 0 {
            s.push_str(" drops!");
        }
        s.chars().take(area.width as usize).collect::<String>()
    };
    let mut lines = Vec::new();
    if let Some(r) = &state.rec_view {
        lines.push(Line::from(Span::styled(
            format!("● {}", row(r)),
            Style::default().fg(theme.accent),
        )));
    }
    for r in state.rec_history.iter().rev() {
        lines.push(Line::from(Span::styled(
            format!("  {}", row(r)),
            theme.text_style(),
        )));
    }
    if lines.is_empty() {
        lines.push(Line::from(Span::styled(
            "  (none yet)".to_string(),
            theme.dim_style(),
        )));
    }
    lines.truncate(area.height as usize);
    lines
}

/// Dim `┊` marks at the channel filter's edges (+/-bw/2 around the center)
/// in the top `rows` rows of `plot`, where the cell is empty.
fn draw_filter_edges(frame: &mut Frame, plot: Rect, span: f64, bw: f64, theme: &Theme, rows: u16) {
    if span <= 0.0 || plot.width == 0 {
        return;
    }
    let cols = plot.width as usize;
    for off in [-bw / 2.0, bw / 2.0] {
        if off.abs() > span / 2.0 {
            continue;
        }
        let c = crate::ui::spectrum::freq_to_col(off, span, cols) as u16;
        for y in plot.y..plot.y + rows.min(plot.height) {
            if let Some(cell) = frame.buffer_mut().cell_mut((plot.x + c, y))
                && cell.symbol() == " "
            {
                cell.set_symbol("┊");
                cell.set_style(theme.dim_style());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_is_one_and_a_half_bandwidths_within_the_channel_rate() {
        assert_eq!(zoom_half_span(2_800.0, 24_000.0), 4_200.0);
        assert_eq!(
            zoom_half_span(10_000.0, 15_625.0),
            7_812.5,
            "AM: what the IF holds"
        );
    }

    #[test]
    fn the_channel_view_shows_the_notches_and_their_switch() {
        use ratatui::{Terminal, backend::TestBackend};
        let mut s = AppState::default();
        s.radio.set_mode(crate::vfo::model::Mode::Am);
        s.vfo_view_visible = true;
        s.zoom_span_hz = 30_000.0;
        s.zoom_db = vec![-80.0; 301];
        s.notch_add(-2_000.0);
        s.notch_add(3_000.0);
        s.nav.set_work_area(true);
        s.nav.focus = crate::ui::nav::Focus::WorkArea;
        let mut hits = HitMap::default();
        let mut term = Terminal::new(TestBackend::new(85, 40)).unwrap();
        term.draw(|f| render_vfo_view(f, f.area(), &s, &s.theme(), &mut hits))
            .unwrap();
        let buf = term.backend().buffer().clone();
        let rows: Vec<String> = (0..40)
            .map(|y| (0..85).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect();
        let title = rows
            .iter()
            .position(|r| r.contains("[Notch:ON]"))
            .expect("the switch");
        assert!(rows[title].contains("Channel 30.0 kHz"), "{}", rows[title]);
        assert!(
            rows[title].contains("2/2 +3000 Hz, 100 Hz wide"),
            "{}",
            rows[title]
        );
        let marks = rows
            .iter()
            .find(|r| r.contains('▼'))
            .expect("the notch marks");
        assert_eq!(marks.matches('▼').count(), 2, "{marks}");
        // the marks sit where the offsets are: -2 kHz left of +3 kHz, both
        // around the middle (the carrier) of a 30 kHz span
        let cols: Vec<usize> = marks
            .chars()
            .enumerate()
            .filter(|(_, c)| *c == '▼')
            .map(|(i, _)| i)
            .collect();
        let plot = 1 + usize::from(crate::ui::spectrum::PLOT_LEFT_COLS);
        let w = crate::ui::spectrum::plot_columns(83) as f64;
        let at = |off: f64| plot as f64 + (off / 30_000.0 + 0.5) * (w - 1.0);
        assert!((cols[0] as f64 - at(-2_000.0)).abs() <= 1.0, "{cols:?}");
        assert!((cols[1] as f64 - at(3_000.0)).abs() <= 1.0, "{cols:?}");
        assert!(
            !rows
                .iter()
                .any(|r| r.contains("Audio") && r.contains("Notch")),
            "the audio waterfall has no notches"
        );
        let switch = hits
            .regions()
            .iter()
            .find(|(_, t)| *t == HitTarget::NotchSwitch)
            .expect("clickable switch");
        assert_eq!(switch.0.y as usize, title);
    }

    #[test]
    fn crop_keeps_the_bins_around_dc() {
        // 8 bins over 8 Hz: 1 Hz per bin, DC at index 4.
        let f: Vec<f32> = (0..8).map(|i| i as f32).collect();
        assert_eq!(crop_centered(&f, 8.0, 2.0), [2.0, 3.0, 4.0, 5.0, 6.0]);
        assert_eq!(
            crop_centered(&f, 8.0, 100.0).len(),
            8,
            "never more than the frame"
        );
        assert!(crop_centered(&[], 8.0, 1.0).is_empty());
    }

    #[test]
    fn audio_bins_run_from_dc_up() {
        // 16 bins over 16 kHz: 1 kHz per bin, DC at 8.
        let f: Vec<f32> = (0..16).map(|i| i as f32).collect();
        assert_eq!(
            audio_bins(&f, 16_000.0, 4_000.0),
            [8.0, 9.0, 10.0, 11.0, 12.0]
        );
    }

    #[test]
    fn snr_compares_the_passband_with_the_noise_floor() {
        // 21 bins over +/-10 Hz; the middle 5 (+/-2 Hz) are 20 dB up.
        let f: Vec<f32> = (0..21)
            .map(|i| if (8..=12).contains(&i) { -40.0 } else { -60.0 })
            .collect();
        let snr = snr_db(&f, 10.0, 4.0).unwrap();
        assert!((snr - 20.0).abs() < 0.01, "{snr}");
        assert_eq!(snr_db(&f, 10.0, 100.0), None, "no noise bins");
    }

    #[test]
    fn meters_show_dashes_until_a_frame_arrives() {
        let mut s = AppState::default();
        assert_eq!(meters_line(&s), "Level --  SNR --  AGC --");
        s.zoom_span_hz = 8_400.0;
        s.view = Some(crate::engine::VfoViewFrame {
            level_db: -42.4,
            agc_gain_db: Some(23.0),
            ..Default::default()
        });
        assert_eq!(meters_line(&s), "Level -42 dBFS  SNR --  AGC +23 dB");
        s.view = Some(crate::engine::VfoViewFrame {
            level_db: -42.4,
            pilot: Some(crate::dsp::stereo::PilotState {
                locked: true,
                level_db: -21.2,
            }),
            ..Default::default()
        });
        assert!(meters_line(&s).ends_with("Stereo ● pilot -21 dB"));
    }
}
