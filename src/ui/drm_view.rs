//! The DRM view (0.4.10, spec 30.3): the zoomed channel (spectrum and
//! waterfall, as Voice), the receiver's state (sync lights, SNR, robustness
//! mode, bandwidth, QAM, delay and Doppler), the services of the multiplex
//! (a click decodes another), the service decoded with its codec, bit rate,
//! language and the broadcast's clock, how many frames decoded, the text
//! messages heard and this session's recordings.

use ratatui::Frame;
use ratatui::layout::{Constraint, Direction, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};

use crate::app::AppState;
use crate::drm::{DrmInfo, RxState, SYNC_NAMES};
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::theme::Theme;

/// Draw the DRM view in `inner`.
pub fn render_drm_view(
    frame: &mut Frame,
    inner: Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let rows = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Percentage(25),
            Constraint::Percentage(18),
            Constraint::Min(8),
        ])
        .split(inner);
    crate::ui::vfo_view::render_channel(frame, rows[0], rows[1], state, theme, hits, false);

    let block = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false))
        .title("DRM");
    let area = block.inner(rows[2]);
    frame.render_widget(block, rows[2]);
    if area.is_empty() {
        return;
    }
    let parts = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(6),
            Constraint::Min(2),
            Constraint::Length(4),
        ])
        .split(area);

    let running = state.run == crate::app::RunState::Running;
    match &state.drm.info {
        Some(info) if info.failed.is_some() && info.counts[0] == 0 => {
            let why = info.failed.clone().unwrap_or_default();
            frame.render_widget(
                Paragraph::new(format!("The DRM decoder did not start: {why}"))
                    .style(theme.off_style())
                    .wrap(Wrap { trim: true }),
                parts[0],
            );
        }
        Some(info) if running => {
            let lines = status_lines(info, state.drm_service(), theme, parts[0], hits);
            frame.render_widget(Paragraph::new(lines), parts[0]);
        }
        _ => crate::ui::vfo_view::note(
            frame,
            parts[0],
            theme,
            if running {
                "(waiting for signal)"
            } else {
                "(stopped)"
            },
        ),
    }

    // ── Text messages, newest first ──────────────────────────────────────
    let tb = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false))
        .title("Text messages");
    let ta = tb.inner(parts[1]);
    frame.render_widget(tb, parts[1]);
    let texts: Vec<Line> = if state.drm.texts.is_empty() {
        vec![Line::from(Span::styled("  (none yet)", theme.dim_style()))]
    } else {
        state
            .drm
            .texts
            .iter()
            .rev()
            .map(|(t, _, text)| {
                Line::from(vec![
                    Span::styled(format!("{} ", hh_mm(*t)), theme.dim_style()),
                    Span::styled(text.clone(), theme.text_style()),
                ])
            })
            .collect()
    };
    frame.render_widget(Paragraph::new(texts).wrap(Wrap { trim: true }), ta);

    // ── Recordings ───────────────────────────────────────────────────────
    let rb = Block::default()
        .borders(Borders::TOP)
        .border_style(theme.border_style(false))
        .title("Recordings (this session)");
    let ra = rb.inner(parts[2]);
    frame.render_widget(rb, parts[2]);
    frame.render_widget(
        Paragraph::new(crate::ui::vfo_view::recording_lines(state, theme, ra)),
        ra,
    );
}

/// "06:31" (UTC) of seconds since the epoch.
fn hh_mm(t: i64) -> String {
    let d = t.rem_euclid(86_400);
    format!("{:02}:{:02}", d / 3600, d / 60 % 60)
}

/// A sync light's glyph and style.
fn light(s: RxState, theme: &Theme) -> (&'static str, Style) {
    match s {
        RxState::Ok => ("●", Style::default().fg(theme.accent)),
        RxState::CrcError => ("×", theme.off_style()),
        RxState::DataError => ("◐", theme.off_style()),
        RxState::None => ("○", theme.dim_style()),
    }
}

fn opt(v: Option<f32>, fmt: impl Fn(f32) -> String) -> String {
    v.map_or("--".to_string(), fmt)
}

/// The status lines; the service buttons are recorded in `hits`.
pub fn status_lines(
    info: &DrmInfo,
    chosen: u8,
    theme: &Theme,
    area: Rect,
    hits: &mut HitMap,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();

    // 1: sync lights, SNR, MER
    let mut l = Vec::new();
    for (name, s) in SYNC_NAMES.iter().zip(info.sync) {
        let (g, st) = light(s, theme);
        l.push(Span::styled(format!("{name} "), theme.text_style()));
        l.push(Span::styled(format!("{g}  "), st));
    }
    l.push(Span::styled(
        format!(
            "SNR {}  MER {}",
            opt(info.snr_db, |v| format!("{v:.1} dB")),
            opt(info.mer_db, |v| format!("{v:.1} dB"))
        ),
        theme.text_style(),
    ));
    lines.push(Line::from(l));

    // 2: the signal
    let mut sig = info.signal_summary();
    if sig.is_empty() {
        sig = if info.locked {
            "Signal found".into()
        } else {
            "Searching for a DRM signal".into()
        };
    }
    if let Some(d) = info.delay_ms {
        sig += &format!("  Delay {d:.1} ms");
    }
    if let Some(d) = info.doppler_hz {
        sig += &format!("  Doppler {d:.1} Hz");
    }
    lines.push(Line::from(Span::styled(sig, theme.text_style())));

    // 3: the services, as buttons
    let mut l = vec![Span::styled("Services ", theme.text_style())];
    let mut x = area.x + 9;
    let y = area.y + lines.len() as u16;
    if info.services.is_empty() {
        l.push(Span::styled("--", theme.dim_style()));
    }
    for s in &info.services {
        let kind = if s.audio { "" } else { " (data)" };
        let text = format!("[{} {}{kind}]", s.index + 1, s.label);
        let width = text.chars().count() as u16;
        let style = theme.field_style(s.index == chosen, false);
        if x < area.x + area.width {
            hits.push(
                Rect::new(x, y, width.min(area.x + area.width - x), 1),
                HitTarget::DrmService(s.index),
            );
        }
        x += width + 1;
        l.push(Span::styled(text, style));
        l.push(Span::raw(" "));
    }
    lines.push(Line::from(l));

    // 4: the service decoded
    let mut l = Vec::new();
    if info.label.is_empty() {
        l.push(Span::styled("No service decoded yet", theme.dim_style()));
    } else {
        l.push(Span::styled(
            info.label.clone(),
            Style::default().fg(theme.accent),
        ));
        let mut rest = String::new();
        if !info.codec.is_empty() {
            rest += &format!("  {}", info.codec);
        }
        if info.bitrate_kbps > 0.0 {
            rest += &format!(" {:.1} kbit/s", info.bitrate_kbps);
        }
        if !info.codec.is_empty() {
            rest += if info.stereo { " stereo" } else { " mono" };
        }
        let lang: Vec<&str> = [info.country.as_str(), info.language.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect();
        if !lang.is_empty() {
            rest += &format!("  {}", lang.join("/"));
        }
        if let Some(t) = &info.time {
            rest += &format!("  {t}");
        }
        l.push(Span::styled(rest, theme.text_style()));
        if !info.codec.is_empty() && !info.codec_supported {
            let hint = if info.codec == "xHE-AAC" {
                "  no xHE-AAC decoder: install libfdk-aac2"
            } else {
                "  no decoder for this codec"
            };
            l.push(Span::styled(hint, theme.off_style()));
        }
    }
    lines.push(Line::from(l));

    // 5: what decoded
    let c = info.counts;
    let ratio = info
        .audio_ratio()
        .map_or(String::new(), |r| format!(" ({:.1} %)", 100.0 * r));
    lines.push(Line::from(Span::styled(
        format!(
            "Decoded: audio {}/{}{ratio}  FAC {}/{}  SDC {}/{}",
            c[5], c[4], c[1], c[0], c[3], c[2]
        ),
        theme.dim_style(),
    )));

    // 6: a failure
    if let Some(e) = &info.failed {
        lines.push(Line::from(Span::styled(
            format!("The decoder stopped: {e}"),
            theme.off_style(),
        )));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drm::DrmService;

    fn text(lines: &[Line]) -> String {
        lines
            .iter()
            .map(|l| {
                l.spans
                    .iter()
                    .map(|s| s.content.as_ref())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_status_says_what_the_receiver_knows() {
        let theme = Theme::builtin_retro();
        let mut hits = HitMap::default();
        let info = DrmInfo {
            sync: [
                RxState::Ok,
                RxState::Ok,
                RxState::Ok,
                RxState::Ok,
                RxState::CrcError,
                RxState::None,
            ],
            locked: true,
            snr_db: Some(14.46),
            mode: Some('B'),
            bandwidth_khz: Some(10.0),
            long_interleaving: true,
            sdc_qam: 4,
            msc_qam: 16,
            delay_ms: Some(1.85),
            services: vec![
                DrmService {
                    index: 0,
                    label: "KTWR  Japanese".into(),
                    audio: true,
                },
                DrmService {
                    index: 1,
                    label: "Slides".into(),
                    audio: false,
                },
            ],
            label: "KTWR  Japanese".into(),
            codec: "xHE-AAC".into(),
            bitrate_kbps: 13.18,
            country: "jp".into(),
            language: "jpn".into(),
            counts: [10, 9, 4, 3, 100, 90],
            ..Default::default()
        };
        let area = Rect::new(2, 5, 100, 6);
        let t = text(&status_lines(&info, 1, &theme, area, &mut hits));
        assert!(t.contains("FAC ●"), "{t}");
        assert!(t.contains("SDC ×"), "{t}");
        assert!(t.contains("SNR 14.5 dB  MER --"), "{t}");
        assert!(
            t.contains("Mode B  10 kHz  long  SDC 4-QAM  MSC 16-QAM  Delay 1.9 ms"),
            "{t}"
        );
        assert!(t.contains("[1 KTWR  Japanese] [2 Slides (data)]"), "{t}");
        assert!(t.contains("xHE-AAC 13.2 kbit/s mono  jp/jpn"), "{t}");
        assert!(t.contains("install libfdk-aac2"), "{t}");
        assert!(
            t.contains("audio 90/100 (90.0 %)  FAC 9/10  SDC 3/4"),
            "{t}"
        );
        // the buttons are on row 3 (y = 7): "Services " then "[1 KTWR  Japanese] "
        assert_eq!(hits.hit(11, 7), Some(HitTarget::DrmService(0)));
        assert_eq!(hits.hit(28, 7), Some(HitTarget::DrmService(0)));
        assert_eq!(hits.hit(30, 7), Some(HitTarget::DrmService(1)));
    }

    #[test]
    fn nothing_known_yet_reads_as_searching() {
        let theme = Theme::builtin_retro();
        let mut hits = HitMap::default();
        let t = text(&status_lines(
            &DrmInfo::default(),
            0,
            &theme,
            Rect::new(0, 0, 80, 6),
            &mut hits,
        ));
        assert!(t.contains("Searching for a DRM signal"), "{t}");
        assert!(t.contains("Services --"), "{t}");
        assert!(t.contains("No service decoded yet"), "{t}");
        assert_eq!(hh_mm(1_764_225_060), "06:31");
    }
}
