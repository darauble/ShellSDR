//! Rendering: draw the whole app to a ratatui frame.
//!
//! Step 1 seam: a pure `render` function from `AppState` to a frame, tested via
//! `TestBackend` buffer assertions. It realizes the spec layout, labels every
//! control (visibility invariant), frames the focused region, and shows an
//! `OFF` note on a disabled spectrum/waterfall area.

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Alignment;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, StatefulWidget, Widget};

use crate::app::{AppState, RunState, TuneMode};
use crate::source::model::{SourceKind, SourceModule};
use crate::ui::global::GlobalField;
use crate::ui::mouse::{HitMap, HitTarget};
use crate::ui::nav::Focus;
use crate::ui::theme::Theme;
use crate::vfo::radio::{RadioField, RadioModule};

/// The glyph at a block title's start: `[+]` folded, `[-]` unfolded, or
/// its place from the top while Ctrl is held (`[5]`, spec 68).
fn fold_glyph(state: &AppState, slot: crate::ui::panel::Slot, collapsed: bool) -> String {
    match crate::ui::panel::slot_number(state, slot) {
        Some(n) if state.module_numbers => format!("[{n}]"),
        _ if collapsed => "[+]".into(),
        _ => "[-]".into(),
    }
}

/// A bordered block whose title shows a collapse glyph, with border
/// highlighted when focused. A folded module is its title line alone
/// (0.4.16): `─[+] Bookmarks [General]─────`, no frame below.
fn module_block<'a>(
    title: &str,
    glyph: &str,
    focused: bool,
    collapsed: bool,
    theme: &Theme,
) -> Block<'a> {
    let border = theme.border_style(focused);
    if collapsed {
        return Block::default()
            .borders(Borders::TOP)
            .border_style(border)
            .title(Line::from(vec![
                Span::styled("─", border),
                Span::raw(format!("{glyph} {title}")),
            ]));
    }
    Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .title(format!("{glyph} {title}"))
}

/// Column of the `[x]` in the Bookmarks module's title (`[-] Bookmarks `
/// from column 1).
const BOOKMARKS_ENABLE_X: u16 = 15;
/// The same for the Stations module (`[-] Stations `).
const STATIONS_ENABLE_X: u16 = 14;

/// A left-panel module's title. A folded module adds a summary of its
/// state: the source kind, the active VFO, the selected bookmark list,
/// whether the scheduler is on...
fn module_title(state: &AppState, f: Focus, collapsed: bool) -> String {
    let check = |on: bool| if on { "[x]" } else { "[ ]" };
    let (base, extra) = match f {
        Focus::Source => (
            "Source".to_string(),
            match state.source.kind {
                SourceKind::SoapySdr => "SoapySDR",
                SourceKind::File => "File",
                SourceKind::Network => "Network",
            }
            .to_string(),
        ),
        Focus::Radio => ("Radio".to_string(), state.radio.active().name.clone()),
        Focus::Bookmarks => (
            format!("Bookmarks {}", check(state.bookmarks.enabled)),
            state
                .bookmarks
                .current_list()
                .map_or("-".to_string(), |l| l.name.clone()),
        ),
        Focus::Stations => (
            format!("Stations {}", check(state.stations.cfg.on)),
            crate::ui::stations_view::folded_summary(state),
        ),
        Focus::Schedule => (
            "Schedule".to_string(),
            (if state.schedule.scheduler.enabled {
                "On"
            } else {
                "Off"
            })
            .to_string(),
        ),
        Focus::Report => (
            "Report".to_string(),
            crate::ui::report_view::folded_summary(state),
        ),
        Focus::Bandplan => (
            "Bandplan".to_string(),
            crate::ui::bandplan_view::folded_summary(state),
        ),
        Focus::Global | Focus::WorkArea => (String::new(), String::new()),
    };
    if collapsed {
        format!("{base} [{extra}]")
    } else {
        base
    }
}

/// Draw the whole application.
pub fn render(frame: &mut Frame, state: &AppState) {
    let _ = render_with_hits(frame, state);
}

/// Draw the whole application and return the clickable regions of the
/// frame (for mouse hit-testing against what the user actually sees).
pub fn render_with_hits(frame: &mut Frame, state: &AppState) -> HitMap {
    let mut hits = HitMap::default();
    let theme = state.theme();
    let area = frame.area();
    let r = state.work_regions(area);

    // ── Global controls bar ─────────────────────────────────────────────
    render_global_bar(frame, r.global_bar, state, &theme, &mut hits);

    // ── Left panel: Source / Radio / Bookmarks as a scrollable column ────
    // Reconcile scroll with the current viewport (handles resize + keeps the
    // focused field in view), then render the module stack into an off-screen
    // buffer of the full content height and blit the visible slice.
    render_left_panel(frame, r.left_panel, state, &theme, &mut hits);

    // ── Work Area: tab row (Tabs) and the active VFO's view ──────────────
    render_tab_row(frame, r.tab_row, state, &theme, &mut hits);
    if !r.vfo_view.is_empty() {
        // under the view's own targets (pushed after it)
        hits.push(r.vfo_view, HitTarget::WorkAreaBody);
        if state.work_owner == crate::ui::page::WorkOwner::Vfo {
            crate::ui::vfo_view::render_vfo_view(frame, r.vfo_view, state, &theme, &mut hits);
        } else {
            crate::ui::page::render_page(frame, r.vfo_view, state, &theme, &mut hits);
        }
    }

    // ── Bookmarks strip (none when bookmarks are off) ───────────────────
    if !r.bookmarks.is_empty() {
        render_bookmark_strip(frame, r.bookmarks, state, &theme, &mut hits);
    }

    // ── Spectrum ────────────────────────────────────────────────────────
    render_spectrum_region(frame, r.spectrum, state, &theme, &mut hits);

    // ── Waterfall ───────────────────────────────────────────────────────
    render_waterfall_region(frame, r.waterfall, state, &theme, &mut hits);

    // ── Status bar ──────────────────────────────────────────────────────
    let source_label = state
        .source
        .source_label()
        .unwrap_or_else(|| "No source".to_string());
    let run_label = match state.run {
        RunState::Running => "Running",
        RunState::Stopped => "Stopped",
    };
    let mode_label = state.radio.active().mode_label();
    let run_style = match state.run {
        RunState::Running => theme.text_style(),
        RunState::Stopped => theme.dim_style(),
    };
    let mut status_spans = vec![
        Span::raw(format!("ShellSDR  |  {source_label}  |  ")),
        Span::styled(run_label, run_style),
        Span::raw(format!("  |  {mode_label}")),
    ];
    // Several VFOs (1.0.0, spec 37.4): which one is heard and tuned, and
    // how many more there are.
    let n = state.radio.vfos().len();
    if n > 1 {
        status_spans.push(Span::raw(format!(
            " on {}, +{} VFO{}",
            state.radio.active().name,
            n - 1,
            if n > 2 { "s" } else { "" }
        )));
    }
    if state.run == RunState::Running {
        status_spans.push(Span::raw(format!(
            "  |  DSP {:.0}%",
            state.dsp_load * 100.0
        )));
        if state.dsp_overflows > 0 {
            // Lost IQ blocks are audible clicks: make them stand out.
            status_spans.push(Span::styled(
                format!("  OVF {}", state.dsp_overflows),
                Style::default().fg(theme.accent),
            ));
        }
    }
    // Recording (spec 37.4): the file of the one VFO recording, `REC n`
    // when several do.
    let recording: Vec<&crate::vfo::model::Vfo> =
        state.radio.vfos().iter().filter(|v| v.recording).collect();
    let rec_text = match recording.as_slice() {
        [] => None,
        [v] => {
            let view = if v.name == state.radio.active().name {
                state.rec_view.as_ref()
            } else {
                state.parked.rec_view(&v.name)
            };
            view.map(|r| {
                let who = if state.schedule.scheduler.current_job().is_some() {
                    "SCHED "
                } else {
                    ""
                };
                format!("{who}REC {}", r.file)
            })
        }
        many => Some(format!("REC {}", many.len())),
    };
    if let Some(t) = rec_text {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(t, Style::default().fg(theme.accent)));
    }
    if let Some(l) = state
        .source
        .network
        .link
        .as_ref()
        .filter(|_| state.source.kind == crate::source::model::SourceKind::Network)
    {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(format!("Network: {l}"), theme.text_style()));
    }
    if let Some(v) = &state.source.share.viewer {
        status_spans.push(Span::raw("  |  "));
        let ip = v.split(' ').next().unwrap_or(v);
        // the viewer line ends with its audio: "(window, 120x40, Opus 32 kb/s)"
        let audio = v
            .rsplit(", ")
            .next()
            .map(|a| a.trim_end_matches(')'))
            .unwrap_or("");
        status_spans.push(Span::styled(
            format!("Shared: viewer {ip}, {audio}"),
            Style::default().fg(theme.accent),
        ));
    }
    if let Some(w) = &state.file_warning {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(
            format!("READ-ONLY: {w}"),
            Style::default().fg(theme.accent),
        ));
    }
    // A DSC alert stands out wherever the user looks (seed ALR-02).
    if let Some(a) = state.dsc.as_ref().and_then(|d| d.alert()) {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(
            format!("{}: {}", a.summary, a.body),
            Style::default()
                .fg(ratatui::style::Color::White)
                .bg(ratatui::style::Color::Red)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ));
    }
    if let Some(a) = state.hfdl.as_ref().and_then(|d| d.alert()) {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(
            format!("HFDL {}", a.summary),
            Style::default()
                .fg(ratatui::style::Color::White)
                .bg(ratatui::style::Color::Red)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ));
    }
    if let Some(a) = state.navtex.as_ref().and_then(|d| d.alert()) {
        status_spans.push(Span::raw("  |  "));
        status_spans.push(Span::styled(
            a.summary.clone(),
            Style::default()
                .fg(ratatui::style::Color::White)
                .bg(ratatui::style::Color::Red)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ));
    }
    if state.arrange.is_some() {
        status_spans = vec![Span::styled(
            crate::arrange_app::HINT,
            Style::default().fg(theme.accent),
        )];
    }
    let status = Paragraph::new(Line::from(status_spans)).style(theme.dim_style());
    frame.render_widget(status, r.status_bar);

    // ── Modal dialogs: bookmark editor, then text prompt ─────────────────
    // On the Bookmarks page the editor is drawn in the page (spec 19.4).
    if let Some(ed) = &state.bm_editor
        && !(state.page_shown() && state.work_owner == crate::ui::page::WorkOwner::Bookmarks)
    {
        let full = frame.area();
        crate::ui::bookmark_view::render_editor(ed, full, &theme, frame.buffer_mut(), &mut hits);
    }
    // On the Schedule page the editor is drawn in the page (spec 19.5).
    if let Some(ed) = &state.sched_editor
        && !(state.page_shown() && state.work_owner == crate::ui::page::WorkOwner::Schedule)
    {
        let full = frame.area();
        let span = state.sched_editor_span();
        crate::ui::schedule_view::render_sched_editor(
            ed,
            &span,
            full,
            &theme,
            frame.buffer_mut(),
            &mut hits,
        );
    }
    if let Some(ed) = &state.sched_group_editor
        && !(state.page_shown() && state.work_owner == crate::ui::page::WorkOwner::Schedule)
    {
        let full = frame.area();
        crate::ui::schedule_view::render_group_editor(
            ed,
            full,
            &theme,
            frame.buffer_mut(),
            &mut hits,
        );
    }
    if let Some(b) = &state.file_browser {
        let full = frame.area();
        crate::ui::file_browser::render_browser(b, full, &theme, frame.buffer_mut(), &mut hits);
    }
    if let Some(p) = &state.prompt {
        let full = frame.area();
        let browse = state.prompt_target.is_some_and(|t| t.is_browsable());
        let ph = crate::ui::prompt::render_prompt(p, browse, full, &theme, frame.buffer_mut());
        hits.push(ph.frame, HitTarget::PromptFrame);
        hits.push(ph.field, HitTarget::PromptField);
        hits.push(ph.ok, HitTarget::PromptOk);
        hits.push(ph.cancel, HitTarget::PromptCancel);
        if browse {
            hits.push(ph.browse, HitTarget::PromptBrowse);
        }
    }

    // ── Modal selection popup (drawn last, over everything) ──────────────
    if let Some(popup) = &state.popup {
        // A page's pickers and confirmations open over the page.
        let full = if state.page_shown() && !r.vfo_view.is_empty() {
            r.vfo_view
        } else {
            frame.area()
        };
        let ph = crate::ui::popup::render_popup(popup, full, &theme, frame.buffer_mut());
        hits.push(ph.frame, HitTarget::PopupFrame);
        for (rect, i) in ph.items {
            hits.push(rect, HitTarget::PopupItem(i));
        }
    }

    // ── Help popup (topmost: it can be opened over anything) ─────────────
    if let Some(h) = &state.help {
        let full = frame.area();
        let rect = crate::ui::help::render_help(h, full, &theme, frame.buffer_mut());
        hits.push(rect, HitTarget::HelpFrame);
    }
    apply_background(frame.buffer_mut(), &theme);
    hits
}

/// Paint the theme's background (and text color) into every cell that has
/// none of its own: the frame's empty space, cleared popups and the
/// off-screen panel. Cells that set a color keep it.
fn apply_background(buf: &mut ratatui::buffer::Buffer, theme: &Theme) {
    use ratatui::style::Color;
    for cell in buf.content.iter_mut() {
        if cell.bg == Color::Reset {
            cell.bg = theme.background;
        }
        if cell.fg == Color::Reset {
            cell.fg = theme.text;
        }
    }
}

/// A span tagged with the hit target its cells belong to (if clickable).
pub(crate) type Tagged = (Span<'static>, Option<HitTarget>);

/// Record the hit rects of a row of tagged spans drawn from (`x0`, `y`),
/// clipped to `max_w` columns. Mirrors how ratatui lays spans out: left to
/// right by display width.
pub(crate) fn record_spans(hits: &mut HitMap, x0: u16, y: u16, max_w: u16, tagged: &[Tagged]) {
    let end = x0.saturating_add(max_w);
    let mut x = x0;
    for (span, target) in tagged {
        let w = span.width() as u16;
        let x1 = x.saturating_add(w).min(end);
        if let Some(t) = target
            && x1 > x
        {
            hits.push(ratatui::layout::Rect::new(x, y, x1 - x, 1), *t);
        }
        x = x.saturating_add(w);
        if x >= end {
            break;
        }
    }
}

/// The plain line of a row of tagged spans.
pub(crate) fn untag(tagged: &[Tagged]) -> Line<'static> {
    Line::from(tagged.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>())
}

/// The `Vol[####----]` bar for a 0.0..=1.0 volume as tagged spans: the
/// brackets select the control, each segment is individually clickable.
fn volume_spans(v: f32, style: Style) -> Vec<Tagged> {
    use crate::ui::mouse::VOLUME_SEGMENTS;
    let n = VOLUME_SEGMENTS;
    let filled = (v.clamp(0.0, 1.0) * f32::from(n)).round() as u8;
    let vol = Some(HitTarget::Global(GlobalField::Volume));
    let mut spans = vec![(Span::styled("Vol[", style), vol)];
    for i in 0..n {
        let glyph = if i < filled { "#" } else { "-" };
        spans.push((
            Span::styled(glyph, style),
            Some(HitTarget::VolumeSegment(i)),
        ));
    }
    spans.push((Span::styled("]", style), vol));
    spans
}

/// Render the Global Controls bar: two lines of controls, each drawn in its
/// idle/selected/editing style, with the center frequency using the shared
/// digit editor (highlighted digit while editing).
fn render_global_bar(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let focused_region = state.nav.focus == Focus::Global;
    let cur = state.global_field;
    let editing = state.global_editing;
    // A control's style: selected only when the Global region is focused and
    // the cursor is on it; editing only for the center frequency.
    let gstyle = |f: GlobalField| {
        theme.field_style(
            focused_region && cur == f,
            focused_region && editing && cur == f,
        )
    };
    let g = |f: GlobalField| Some(HitTarget::Global(f));

    let run_label = match state.run {
        RunState::Stopped => "[Start]",
        RunState::Running => "[Stop]",
    };
    let spectrum_label = if state.spectrum_on {
        "[Spectrum:ON]"
    } else {
        "[Spectrum:OFF]"
    };
    let waterfall_label = if state.waterfall_on {
        "[Waterfall:ON]"
    } else {
        "[Waterfall:OFF]"
    };
    let tune_label = match state.tune_mode {
        TuneMode::Center => "[Center]",
        TuneMode::Pan => "[Pan]",
        TuneMode::Free => "[Free]",
    };

    let layout_label = match state.work_area.layout {
        crate::config::WorkAreaLayout::Tabs => "[Tabs]",
        crate::config::WorkAreaLayout::Split => "[Split]",
    };
    let mut line1: Vec<Tagged> = vec![
        (
            Span::styled(run_label, gstyle(GlobalField::StartStop)),
            g(GlobalField::StartStop),
        ),
        (Span::styled("  ", theme.text_style()), None),
    ];
    line1.extend(volume_spans(state.volume, gstyle(GlobalField::Volume)));
    let mute_label = if state.muted { "[x] Mute" } else { "[ ] Mute" };
    line1.extend([
        (Span::styled("  ", theme.text_style()), None),
        (
            Span::styled(mute_label, gstyle(GlobalField::Mute)),
            g(GlobalField::Mute),
        ),
        (Span::styled("  ", theme.text_style()), None),
        (
            Span::styled(spectrum_label, gstyle(GlobalField::Spectrum)),
            g(GlobalField::Spectrum),
        ),
        (Span::styled(" ", theme.text_style()), None),
        (
            Span::styled(waterfall_label, gstyle(GlobalField::Waterfall)),
            g(GlobalField::Waterfall),
        ),
        (Span::styled(" ", theme.text_style()), None),
        (
            Span::styled(layout_label, gstyle(GlobalField::Layout)),
            g(GlobalField::Layout),
        ),
    ]);

    // Center-frequency line: "Center: <digits> Hz" + tune mode + theme.
    let freq_style = gstyle(GlobalField::Frequency);
    let mut line2: Vec<Tagged> = vec![(
        Span::styled("Center: ", freq_style),
        g(GlobalField::Frequency),
    )];
    let freq_spans = frequency_digit_spans(
        &state.center_freq,
        freq_style,
        focused_region && editing && cur == GlobalField::Frequency,
        theme,
    );
    line2.extend(freq_spans.into_iter().map(|(s, pos)| {
        let t = match pos {
            Some(p) => Some(HitTarget::CenterDigit(p)),
            None => g(GlobalField::Frequency),
        };
        (s, t)
    }));
    line2.push((Span::styled("   ", theme.text_style()), None));
    line2.push((
        Span::styled(tune_label, gstyle(GlobalField::CenterFree)),
        g(GlobalField::CenterFree),
    ));
    line2.push((Span::styled("  ", theme.text_style()), None));
    line2.push((
        Span::styled(
            format!("Theme:[{}]", theme.name),
            gstyle(GlobalField::Theme),
        ),
        g(GlobalField::Theme),
    ));
    line2.push((Span::styled("  ", theme.text_style()), None));
    // Panel width stepper: the arrows are click targets of their own.
    let pstyle = gstyle(GlobalField::Panel);
    let shown = crate::ui::layout::left_panel_width(state.left_panel_width, area.width);
    line2.extend([
        (Span::styled("Panel:[", pstyle), g(GlobalField::Panel)),
        (Span::styled("◂", pstyle), Some(HitTarget::PanelStep(false))),
        (
            Span::styled(format!(" {shown} "), pstyle),
            g(GlobalField::Panel),
        ),
        (Span::styled("▸", pstyle), Some(HitTarget::PanelStep(true))),
        (Span::styled("]", pstyle), g(GlobalField::Panel)),
    ]);
    line2.push((Span::styled("  ", theme.text_style()), None));
    line2.push((
        Span::styled(
            if state.arrange.is_some() {
                "[Done]"
            } else {
                "[Arrange]"
            },
            gstyle(GlobalField::Arrange),
        ),
        g(GlobalField::Arrange),
    ));
    line2.push((Span::styled("  ", theme.text_style()), None));
    line2.push((
        Span::styled("[?] Help", gstyle(GlobalField::Help)),
        g(GlobalField::Help),
    ));

    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(focused_region))
        .title(concat!(
            "Global Controls - ShellSDR v",
            env!("CARGO_PKG_VERSION")
        ));
    let inner = block.inner(area);
    for (row, line) in [&line1, &line2].into_iter().enumerate() {
        if (row as u16) < inner.height {
            record_spans(hits, inner.x, inner.y + row as u16, inner.width, line);
        }
    }
    let para = Paragraph::new(vec![untag(&line1), untag(&line2)]).block(block);
    frame.render_widget(para, area);
}

/// The Work Area's tab row (Tabs layout): `[Spectrum]` and
/// `[Master: Voice]`, the shown one highlighted; both are click targets.
fn render_tab_row(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    use crate::config::WorkAreaTab;
    if area.is_empty() {
        return;
    }
    let v = state.radio.active();
    let tab = |t: WorkAreaTab, label: String| {
        let style = if state.work_area.tab == t {
            theme
                .field_style(true, false)
                .add_modifier(ratatui::style::Modifier::REVERSED)
        } else {
            theme.dim_style()
        };
        (
            Span::styled(format!("[{label}]"), style),
            Some(HitTarget::WorkTab(t)),
        )
    };
    // A module's page takes the VFO's tab (spec 19.2).
    let (second, hint) = match state.work_owner {
        crate::ui::page::WorkOwner::Vfo => (
            format!("{}: {}", v.name, state.radio.type_label()),
            "  w: switch, l: Split".to_string(),
        ),
        o => (
            o.label().to_string(),
            format!("  w: switch, l: Split, Esc: back to {}", v.name),
        ),
    };
    let line: Vec<Tagged> = vec![
        (Span::raw(" "), None),
        tab(WorkAreaTab::Spectrum, "Spectrum".to_string()),
        (Span::raw(" "), None),
        tab(WorkAreaTab::Vfo, second),
        (Span::styled(hint, theme.dim_style()), None),
    ];
    record_spans(hits, area.x, area.y, area.width, &line);
    frame.render_widget(Paragraph::new(untag(&line)), area);
}

/// Render the Spectrum region: a titled border, then either an `OFF` note
/// (disabled), an idle note (enabled but no frame yet), or the live spectrum.
fn render_spectrum_region(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    // Title shows the dB window + mode so the (keyboard-adjustable) range is a
    // visible, labeled control (no hidden shortcuts).
    let r = &state.db_range;
    let mode = if r.auto { "auto" } else { "man" };
    let title = format!(
        "Spectrum  [{:.0}..{:.0} dB {}]  Zoom: {}",
        r.min,
        r.max,
        mode,
        state.spectrum_zoom_label()
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(false))
        .title(title);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if !state.spectrum_on {
        let off = Paragraph::new("OFF")
            .alignment(Alignment::Center)
            .style(theme.off_style());
        frame.render_widget(off, inner);
        return;
    }
    push_plot_hit(hits, inner);
    if state.spectrum.is_empty() {
        let idle = Paragraph::new("(waiting for signal)")
            .alignment(Alignment::Center)
            .style(theme.dim_style());
        frame.render_widget(idle, inner);
        return;
    }
    // The bandplan (spec 29) takes the row above the frequency ruler, when
    // the plot keeps a few rows.
    let plan = state.bandplan.shown().filter(|_| inner.height >= 6);
    let band_rows = u16::from(plan.is_some());
    let n = state.spectrum.len();
    let win = state.spectrum_window(n);
    let view = crate::ui::spectrum::SpectrumView {
        frame_db: win.crop(&state.spectrum, n),
        center_hz: win.center_hz,
        span_hz: win.span_hz,
        dc_hz: state.center_hz() as f64,
        vfo_hz: state.radio.active().frequency_hz as f64,
        db_min: r.min,
        db_max: r.max,
        reserve: band_rows,
        vfos: spectrum_vfos(state),
        bookmarks: state.strip_items().iter().map(|b| b.hz).collect(),
    };
    crate::ui::spectrum::render_spectrum(&view, inner, theme, frame.buffer_mut());
    use crate::ui::spectrum::{PLOT_LEFT_COLS, plot_columns};
    // A click on a VFO's label makes it active (spec 37.4); a graphical
    // viewer draws the labels where the terminal does (0.5.11).
    let mut labels = Vec::new();
    let mut station_names = Vec::new();
    if inner.height >= 3 + band_rows {
        let plot_x = inner.x + PLOT_LEFT_COLS.min(inner.width);
        let plot_h = inner.height.saturating_sub(1 + band_rows);
        let rows = crate::ui::spectrum::vfo_label_rows(plot_h);
        labels = crate::ui::spectrum::vfo_labels(&view, plot_columns(inner.width), rows);
        for l in &labels {
            let w = l.text.chars().count() as u16;
            hits.push(
                ratatui::layout::Rect::new(plot_x + l.col as u16, inner.y + l.row as u16, w, 1),
                HitTarget::VfoBlock(l.index as u8),
            );
        }
        // RDS (0.6.7-b): the stations' names where they were heard, in the
        // plot's bottom row
        let cols = plot_columns(inner.width);
        let mut next_free = 0usize;
        let mut names: Vec<(f64, String)> = state
            .rds
            .logs()
            .iter()
            .filter_map(|l| Some((l.freq_hz() as f64, l.station_name()?)))
            .collect();
        names.sort_by(|a, b| a.0.total_cmp(&b.0));
        let y = inner.y + plot_h.saturating_sub(1);
        for (hz, name) in names {
            let off = hz - view.center_hz;
            if off.abs() > view.span_hz / 2.0 {
                continue;
            }
            let c = crate::ui::spectrum::freq_to_col(off, view.span_hz, cols);
            let w = name.chars().count();
            let start = c.saturating_sub(w / 2);
            if start < next_free || start + w > cols {
                continue;
            }
            station_names.push((y - inner.y, start as u16, name.clone(), rgb(theme.accent)));
            frame.buffer_mut().set_string(
                plot_x + start as u16,
                y,
                &name,
                ratatui::style::Style::default()
                    .fg(theme.accent)
                    .add_modifier(ratatui::style::Modifier::BOLD),
            );
            next_free = start + w + 1;
        }
    }
    if let Some(plan) = plan {
        let row = ratatui::layout::Rect {
            x: inner.x + PLOT_LEFT_COLS.min(inner.width),
            y: inner.y + inner.height - 2,
            width: plot_columns(inner.width) as u16,
            height: 1,
        };
        crate::ui::bandplan_view::render_bandplan_row(
            frame.buffer_mut(),
            row,
            plan,
            view.center_hz,
            view.span_hz,
            &theme.bandplan,
        );
    }
    // The plot (right of the dB labels, above the bandplan and the ruler)
    // for a graphical viewer.
    hits.overlays.push(crate::remote::wire::Overlay::Spectrum {
        rect: [
            inner.x + PLOT_LEFT_COLS.min(inner.width),
            inner.y,
            plot_columns(inner.width) as u16,
            inner.height.saturating_sub(1 + band_rows),
        ],
        center_hz: view.center_hz,
        span_hz: view.span_hz,
        vfo_hz: view.vfo_hz,
        db_min: r.min,
        db_max: r.max,
        trace: rgb(crate::ui::spectrum::trace_color(theme)),
        center: rgb(theme.dim),
        marker: rgb(theme.field_selected),
        stream: crate::remote::wire::STREAM_MAIN,
        edges_hz: 0.0,
        vfos: overlay_vfos(state, &view.vfos, &labels),
        bookmarks: view.bookmarks.clone(),
        names: station_names,
    });
}

/// The VFOs whose channels a graphical viewer shades on the spectrum: the
/// spectrum's (with several VFOs), else the one VFO's with no name (0.4.40:
/// how wide its filter is shows with Master alone too).
fn overlay_vfos(
    state: &AppState,
    vfos: &[crate::ui::spectrum::SpecVfo],
    labels: &[crate::ui::spectrum::VfoLabel],
) -> Vec<crate::remote::wire::OverlayVfo> {
    let r = &state.radio;
    let one;
    let vfos = if vfos.is_empty() && r.active().enabled {
        one = [crate::ui::spectrum::SpecVfo {
            index: r.active_index(),
            hz: r.active().frequency_hz as f64,
            name: String::new(),
            active: true,
        }];
        &one[..]
    } else {
        vfos
    };
    vfos.iter()
        .map(|sv| {
            let (lo, hi) = r.vfos()[sv.index].channel_extent();
            crate::remote::wire::OverlayVfo {
                hz: sv.hz,
                lo,
                hi,
                name: sv.name.clone(),
                active: sv.active,
                label: labels
                    .iter()
                    .find(|l| l.index == sv.index)
                    .map(|l| (l.row as u16, l.col as u16, l.text.clone())),
            }
        })
        .collect()
}

/// Render the Waterfall region: a titled border, then `OFF` (disabled), an
/// idle note (enabled, no frames yet), or the scrolling spectrogram colored
/// from the theme's `waterfall` gradient through the shared dB range.
fn render_waterfall_region(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    // The title carries the waterfall colors chooser (spec 29): a click or
    // `T` steps it.
    let colors = format!("Colors:[{}]", state.themes.waterfall_label());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(false))
        .title(Line::from(vec![
            Span::raw("Waterfall  "),
            Span::styled(colors.clone(), theme.field_style(false, false)),
        ]));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // ratatui draws the title from the second column.
    let title_x = area.x + 1 + "Waterfall  ".len() as u16;
    let title_w = (colors.chars().count() as u16).min(area.right().saturating_sub(title_x + 1));
    if area.height > 0 && title_w > 0 {
        hits.push(
            ratatui::layout::Rect::new(title_x, area.y, title_w, 1),
            HitTarget::WaterfallColors,
        );
    }
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    if !state.waterfall_on {
        let off = Paragraph::new("OFF")
            .alignment(Alignment::Center)
            .style(theme.off_style());
        frame.render_widget(off, inner);
        return;
    }
    let plot = push_plot_hit(hits, inner);
    if state.waterfall.is_empty() {
        let idle = Paragraph::new("(waiting for signal)")
            .alignment(Alignment::Center)
            .style(theme.dim_style());
        frame.render_widget(idle, inner);
        return;
    }
    let win = state.main_window();
    let n = state.waterfall.iter().next().map_or(0, Vec::len);
    let zoomed = win.b - win.a < n;
    let w = crate::ui::waterfall::Waterfall {
        history: &state.waterfall,
        range: &state.db_range,
        theme,
        // Zoomed: the window's bins over the whole width.
        fit: zoomed,
        crop: zoomed.then(|| (win.a as f64 / n as f64, win.b as f64 / n as f64)),
    };
    // Drawn in the spectrum's plot columns (blank label gutter on the left)
    // so a signal sits under its trace, the VFO marker and its bookmark.
    w.render(plot, frame.buffer_mut());
    hits.overlays.push(crate::remote::wire::Overlay::Waterfall {
        rect: [plot.x, plot.y, plot.width, plot.height],
        center_hz: win.center_hz,
        span_hz: win.span_hz,
        db_min: state.db_range.min,
        db_max: state.db_range.max,
        gradient: theme.waterfall.iter().map(|&(r, g, b)| [r, g, b]).collect(),
        stream: crate::remote::wire::STREAM_MAIN,
        edges_hz: 0.0,
    });
}

/// A theme colour for an overlay (RGB; a named colour as a light grey).
pub(crate) fn rgb(c: ratatui::style::Color) -> [u8; 3] {
    match c {
        ratatui::style::Color::Rgb(r, g, b) => [r, g, b],
        _ => [200, 200, 200],
    }
}

/// The spectrum/waterfall plot area inside `inner` (right of the dB label
/// gutter), recorded as a click-to-tune target. Returns the plot rect.
fn push_plot_hit(hits: &mut HitMap, inner: ratatui::layout::Rect) -> ratatui::layout::Rect {
    use crate::ui::spectrum::{PLOT_LEFT_COLS, plot_columns};
    let cols = plot_columns(inner.width) as u16;
    let plot = ratatui::layout::Rect {
        x: inner.x + PLOT_LEFT_COLS.min(inner.width),
        width: cols,
        ..inner
    };
    hits.push(plot, HitTarget::Plot { x: plot.x, cols });
    plot
}

/// Render the Source module body (inside its bordered block) based on the
/// selected kind. Labels every control (visibility invariant) and highlights
/// the focused field when the Source region is focused.
fn render_source_contents(
    buf: &mut Buffer,
    area: ratatui::layout::Rect,
    src: &SourceModule,
    running: bool,
    focused_region: bool,
    theme: &Theme,
    hits: &mut HitMap,
) {
    use crate::source::model::SourceField;
    let inner = Block::default().borders(Borders::ALL).inner(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    // Clickable rows: every field's whole row (`field_row`, the same mapping
    // `panel::focused_span` relies on); File buttons get their own targets
    // on top, recorded later so they win.
    for f in src.fields() {
        let row = src.field_row(f);
        if row < inner.height {
            hits.push(
                ratatui::layout::Rect::new(inner.x, inner.y + row, inner.width, 1),
                HitTarget::Source(f),
            );
        }
    }
    let cur = src.field();
    // A field is highlighted (selected style) only when the Source region is
    // focused and the cursor is on it.
    let fstyle = |f: SourceField| theme.field_style(focused_region && cur == f, false);

    let mut lines: Vec<Line<'static>> = Vec::new();
    match src.kind {
        SourceKind::SoapySdr => {
            lines.push(Line::from(Span::styled(
                "Kind: [SoapySDR] File Network".to_string(),
                fstyle(SourceField::Kind),
            )));
            let dev = src.selected_device_label().unwrap_or("(no device)");
            lines.push(Line::from(Span::styled(
                format!("Device: {dev}"),
                fstyle(SourceField::Device),
            )));
            lines.extend(soapy_rows(src, &fstyle, theme));
        }
        SourceKind::Network => {
            use crate::source::model::short_bitrate_label;
            let w = inner.width as usize;
            let n = &src.network;
            lines.push(Line::from(Span::styled(
                "Kind: SoapySDR File [Network]".to_string(),
                fstyle(SourceField::Kind),
            )));
            let addr = if n.addr.trim().is_empty() {
                "(ENTER: host:port)".to_string()
            } else {
                ellipsize_start(n.addr.trim(), w.saturating_sub(8))
            };
            lines.push(Line::from(Span::styled(
                format!("Server: {addr}"),
                fstyle(SourceField::NetServer),
            )));
            lines.push(Line::from(match &n.status {
                Some(Ok(info)) => Span::styled(ellipsize_start(info, w), theme.dim_style()),
                Some(Err(e)) => {
                    Span::styled(ellipsize_start(e, w), Style::default().fg(theme.accent))
                }
                None => Span::styled("not asked yet", theme.dim_style()),
            }));
            let token = if n.token.trim().is_empty() {
                "(none)"
            } else {
                "••••••"
            };
            lines.push(Line::from(Span::styled(
                format!("Token: {token}"),
                fstyle(SourceField::NetToken),
            )));
            lines.push(Line::from(Span::styled(
                format!("Compression: {}", short_bitrate_label(n.bitrate)),
                fstyle(SourceField::NetAudio),
            )));
            if n.window {
                lines.push(Line::from(Span::styled(
                    "[Open window]".to_string(),
                    fstyle(SourceField::NetOpen),
                )));
            } else {
                let dev = src.selected_device_label().unwrap_or("(no input)");
                lines.push(Line::from(Span::styled(
                    format!("Device: {dev}"),
                    fstyle(SourceField::Device),
                )));
                lines.extend(soapy_rows(src, &fstyle, theme));
            }
        }
        SourceKind::File => {
            let rows = file_view_rows(src, running, inner.width as usize, &fstyle, theme);
            for (y, r) in rows.iter().enumerate() {
                if (y as u16) < inner.height {
                    record_spans(hits, inner.x, inner.y + y as u16, inner.width, r);
                }
                lines.push(untag(r));
            }
        }
    }
    lines.push(Line::from(Span::styled(
        format!("[{}] Ask to stop", if src.ask_to_stop { "x" } else { " " }),
        fstyle(crate::source::model::SourceField::AskToStop),
    )));
    lines.extend(share_rows(src, inner.width as usize, &fstyle, theme));
    Paragraph::new(lines).render(inner, buf);
}

/// The sharing rows below every kind (0.4.1, spec 22.2): Share, Listen,
/// Token, the status, and while a viewer is connected Mute and Disconnect.
fn share_rows(
    src: &SourceModule,
    w: usize,
    fstyle: &dyn Fn(crate::source::model::SourceField) -> Style,
    theme: &Theme,
) -> Vec<Line<'static>> {
    use crate::source::model::SourceField;
    let sh = &src.share;
    let mut lines = vec![
        Line::from(Span::styled(
            format!("Share: [{}]", if sh.on { "On" } else { "Off" }),
            fstyle(SourceField::ShareOn),
        )),
        Line::from(Span::styled(
            format!(
                "Listen: {}",
                ellipsize_start(&sh.listen, w.saturating_sub(8))
            ),
            fstyle(SourceField::ShareListen),
        )),
        Line::from(Span::styled(
            format!(
                "Token: {}",
                if sh.token.trim().is_empty() {
                    "(none)"
                } else {
                    "••••••"
                }
            ),
            fstyle(SourceField::ShareToken),
        )),
    ];
    let status = match (&sh.viewer, &sh.status) {
        (Some(v), _) => Span::styled(ellipsize_start(v, w), theme.text_style()),
        (None, Some(Ok(t))) => Span::styled(ellipsize_start(t, w), theme.dim_style()),
        (None, Some(Err(e))) => {
            Span::styled(ellipsize_start(e, w), Style::default().fg(theme.accent))
        }
        (None, None) => Span::styled("not shared", theme.dim_style()),
    };
    lines.push(Line::from(status));
    if sh.viewer.is_some() {
        lines.push(Line::from(Span::styled(
            format!(
                "[{}] Mute while viewed",
                if sh.mute_while_viewed { "x" } else { " " }
            ),
            fstyle(SourceField::ShareMute),
        )));
        lines.push(Line::from(Span::styled(
            "[Disconnect]".to_string(),
            fstyle(SourceField::ShareDisconnect),
        )));
    }
    lines
}

/// The rows of an opened device (SoapySDR, or a server's input): rate,
/// decimation, bandwidth, antenna, gains and AGC.
fn soapy_rows(
    src: &SourceModule,
    fstyle: &dyn Fn(crate::source::model::SourceField) -> Style,
    theme: &Theme,
) -> Vec<Line<'static>> {
    use crate::source::model::SourceField;
    let mut lines: Vec<Line<'static>> = Vec::new();
    if let Some(v) = &src.soapy {
        let sr = v
            .selected_sample_rate()
            .map(|r| format!("{:.3} MHz", r / 1e6))
            .unwrap_or_else(|| "-".to_string());
        lines.push(Line::from(Span::styled(
            format!("Sample rate: {sr}"),
            fstyle(SourceField::SampleRate),
        )));
        // Decimation with the resulting effective rate, which is what
        // the spectrum, the VFOs and a baseband recording see.
        let dec = crate::dsp::power_decimator::ratio_label(src.decimation());
        let eff = if src.decimation() > 1 {
            src.effective_sample_rate()
                .map(|r| format!(" ({:.3} MHz)", r / 1e6))
                .unwrap_or_default()
        } else {
            String::new()
        };
        lines.push(Line::from(Span::styled(
            format!("Decimation: {dec}{eff}"),
            fstyle(SourceField::Decimation),
        )));
        let bw = v
            .bandwidths
            .get(v.bandwidth_idx)
            .map(|b| format!("{:.3} MHz", b / 1e6))
            .unwrap_or_else(|| "-".to_string());
        lines.push(Line::from(Span::styled(
            format!("Bandwidth: {bw}"),
            fstyle(SourceField::Bandwidth),
        )));
        if v.antennas.len() > 1 {
            let ant = v
                .antennas
                .get(v.antenna_idx)
                .map(String::as_str)
                .unwrap_or("-");
            lines.push(Line::from(Span::styled(
                format!("Antenna: {ant}"),
                fstyle(SourceField::Antenna),
            )));
        }
        for (i, g) in v.gains.iter().enumerate() {
            // RSP IFGR/RFGR are gain REDUCTIONS (higher = less gain);
            // say so, since that is the opposite of a gain slider.
            let suffix = if g.name.ends_with("GR") {
                " (red.)"
            } else {
                ""
            };
            lines.push(Line::from(Span::styled(
                format!("{}: {:.0} dB{suffix}", g.name, g.value_db),
                fstyle(SourceField::Gain(i)),
            )));
        }
        if v.agc_supported {
            lines.push(Line::from(Span::styled(
                format!("AGC: {}", if v.agc_on { "on" } else { "off" }),
                fstyle(SourceField::Agc),
            )));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "(no device opened)".to_string(),
            theme.text_style(),
        )));
    }
    lines
}

/// `m:ss.t` for a play position / duration.
pub(crate) fn clock_label(seconds: f64) -> String {
    let t = (seconds.max(0.0) * 10.0).floor() as u64;
    format!("{}:{:02}.{}", t / 600, (t / 10) % 60, t % 10)
}

/// Shorten `s` to `w` columns, keeping its end (a file name's frequency and
/// extension are the informative part).
fn ellipsize_start(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    if w == 0 {
        return String::new();
    }
    let tail: String = s.chars().skip(n - (w - 1)).collect();
    format!("…{tail}")
}

/// The File view rows (spec 7.2): Kind, File, file info (or the load error),
/// position with a progress bar, `[Start]/[Stop] [Rewind]`, and the skip
/// rows. Each button is its own click target.
fn file_view_rows(
    src: &SourceModule,
    running: bool,
    width: usize,
    fstyle: &dyn Fn(crate::source::model::SourceField) -> Style,
    theme: &Theme,
) -> Vec<Vec<Tagged>> {
    use crate::source::model::{FileButton, SKIP_SECONDS, SourceField};
    let f = &src.file;
    let mut rows: Vec<Vec<Tagged>> = Vec::new();
    rows.push(vec![(
        Span::styled("Kind: SoapySDR [File] Network", fstyle(SourceField::Kind)),
        None,
    )]);
    let name = src.source_label().unwrap_or_else(|| "(choose)".to_string());
    rows.push(vec![(
        Span::styled(
            format!("File: {}", ellipsize_start(&name, width.saturating_sub(6))),
            fstyle(SourceField::FilePath),
        ),
        None,
    )]);
    let info = match (&f.error, &f.meta) {
        (Some(e), _) => Span::styled(ellipsize_start(e, width), Style::default().fg(theme.accent)),
        (None, Some(m)) => {
            let center = m
                .center_hz
                .map(|c| format!("{:.6} MHz", c as f64 / 1e6))
                .unwrap_or_else(|| "center ?".to_string());
            Span::styled(
                format!("{:.0} kHz  {center}", m.sample_rate as f64 / 1e3),
                theme.dim_style(),
            )
        }
        (None, None) => Span::styled("ENTER on File: open a WAV", theme.dim_style()),
    };
    rows.push(vec![(info, None)]);
    let Some(m) = &f.meta else { return rows };

    let pos = format!(
        "{} / {} ",
        clock_label(f.position_s()),
        clock_label(m.duration_s())
    );
    // At Max: the speed reached, after the bar.
    let speed = match (f.fast, f.speed) {
        (true, Some(x)) => format!(" ▶▶{x:.0}×"),
        (true, None) => " ▶▶".to_string(),
        _ => String::new(),
    };
    let bar_w = width
        .saturating_sub(pos.chars().count() + 2 + speed.chars().count())
        .min(12);
    let filled = if m.frames > 0 {
        ((f.position as f64 / m.frames as f64) * bar_w as f64).round() as usize
    } else {
        0
    };
    rows.push(vec![
        (Span::styled(pos, theme.text_style()), None),
        (
            Span::styled(
                format!(
                    "▕{}{}▏",
                    "█".repeat(filled),
                    "░".repeat(bar_w - filled.min(bar_w))
                ),
                theme.dim_style(),
            ),
            None,
        ),
        (Span::styled(speed, theme.text_style()), None),
    ]);

    let button = |label: String, field: SourceField, b: FileButton| -> Tagged {
        // The row's selected button carries the field highlight; the others
        // stay plain so it is clear which one ENTER presses.
        let sel = src.field() == field && f.selected_button(field) == Some(b);
        let st = if sel {
            fstyle(field)
        } else {
            theme.text_style()
        };
        (Span::styled(label, st), Some(HitTarget::FileButton(b)))
    };
    let start = if running { "[Stop]" } else { "[Start]" };
    rows.push(vec![
        button(
            start.to_string(),
            SourceField::FileTransport,
            FileButton::StartStop,
        ),
        (Span::raw(" "), None),
        button(
            if f.fast { "[1×]" } else { "[Max]" }.to_string(),
            SourceField::FileTransport,
            FileButton::Max,
        ),
        (Span::raw(" "), None),
        button(
            "[Rewind]".to_string(),
            SourceField::FileTransport,
            FileButton::Rewind,
        ),
    ]);
    for (label, field, mk) in [
        (
            "Back: ",
            SourceField::FileBack,
            FileButton::Back as fn(usize) -> FileButton,
        ),
        (
            "Fwd:  ",
            SourceField::FileFwd,
            FileButton::Fwd as fn(usize) -> FileButton,
        ),
    ] {
        let mut r: Vec<Tagged> = vec![(Span::styled(label, theme.text_style()), None)];
        // Spaced buttons when they fit, else packed ("[5s][10s]…").
        let labels: usize = (0..SKIP_SECONDS.len())
            .map(|i| FileButton::skip_label(i).chars().count() + 2)
            .sum();
        let gap = label.len() + labels + SKIP_SECONDS.len() - 1 <= width;
        for i in 0..SKIP_SECONDS.len() {
            if i > 0 && gap {
                r.push((Span::raw(" "), None));
            }
            r.push(button(
                format!("[{}]", FileButton::skip_label(i)),
                field,
                mk(i),
            ));
        }
        rows.push(r);
    }
    rows
}

/// Build the frequency value as styled digit spans (grouped by thousands,
/// trailing " Hz"), with no label prefix, each tagged with its digit position
/// (`None` for separators/unit). While `editing`, the digit at the cursor is
/// highlighted black-on-white. Reused by the VFO and the center bar.
pub(crate) fn frequency_digit_spans(
    freq: &crate::freq::FreqEntry,
    field_style: Style,
    editing: bool,
    theme: &Theme,
) -> Vec<(Span<'static>, Option<usize>)> {
    use crate::freq::DIGIT_POSITIONS;
    let hz = freq.display_hz();
    let cursor = freq.cursor();
    let mut spans = Vec::new();
    for pos in (0..DIGIT_POSITIONS).rev() {
        let p = 10u64.saturating_pow(pos as u32);
        let digit = ((hz / p) % 10) as u8;
        let style = if editing && pos == cursor {
            theme.digit_highlight_style()
        } else {
            field_style
        };
        spans.push((Span::styled(digit.to_string(), style), Some(pos)));
        if pos % 3 == 0 && pos != 0 {
            spans.push((Span::styled(" ", field_style), None));
        }
    }
    spans.push((Span::styled(" Hz", field_style), None));
    spans
}

/// The ALE block's networks in `room` columns: `[HFGCS,HFLink,+2]`, as many
/// names as fit and the count of the rest; `[none]` without any.
fn networks_text(nets: &[String], room: usize) -> String {
    if nets.is_empty() {
        return "[none]".into();
    }
    for shown in (1..=nets.len()).rev() {
        let mut t = nets[..shown].join(",");
        if shown < nets.len() {
            t.push_str(&format!(",+{}", nets.len() - shown));
        }
        let t = format!("[{t}]");
        if t.chars().count() <= room || shown == 1 {
            return t;
        }
    }
    unreachable!()
}

/// Build the VFO frequency line ("Freq: <digits> Hz") as tagged spans: each
/// digit is its own click target, the rest selects the Frequency field.
fn frequency_line(
    freq: &crate::freq::FreqEntry,
    field_style: Style,
    editing: bool,
    theme: &Theme,
) -> Vec<Tagged> {
    let field = Some(HitTarget::Radio(RadioField::Frequency));
    let mut spans = vec![(Span::styled("Freq: ", field_style), field)];
    spans.extend(
        frequency_digit_spans(freq, field_style, editing, theme)
            .into_iter()
            .map(|(s, pos)| (s, pos.map(HitTarget::VfoDigit).or(field))),
    );
    spans
}

/// Render the Radio module body for the active VFO. Each field is drawn
/// in its idle/selected/editing style; the frequency shows the digit cursor
/// only while that field is being edited.
/// The VFO blocks (1.0.0, spec 37.3), one under the other in `area`: the
/// active one is live (its cursor, edits and click targets), the others are
/// drawn from a copy and a click anywhere in them makes them active.
fn render_vfo_blocks(
    buf: &mut Buffer,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    use ratatui::layout::Rect;
    let r = &state.radio;
    let a = r.active_index();
    let focused = state.nav.focus == Focus::Radio;
    let mut y = area.y;
    for (i, h) in crate::ui::panel::vfo_block_heights(state)
        .into_iter()
        .enumerate()
    {
        let rect = Rect::new(area.x, y, area.width, h).intersection(area);
        y += h;
        if rect.height == 0 {
            continue;
        }
        let v = &r.vfos()[i];
        let (block, enable_x) = vfo_block(state, i, focused && i == a, theme, rect.width);
        block.render(rect, buf);
        let n = i as u8;
        hits.push(rect, HitTarget::VfoBlock(n));
        hits.push(
            Rect::new(rect.x + 1, rect.y, 3, 1),
            HitTarget::VfoCollapse(n),
        );
        if enable_x + 3 <= rect.width {
            hits.push(
                Rect::new(rect.x + enable_x, rect.y, 3, 1),
                HitTarget::VfoEnable(n),
            );
        }
        if v.collapsed {
            continue;
        }
        if i == a {
            render_radio_contents(buf, rect, state, r, true, theme, hits);
        } else {
            let shown = r.viewed_as(i);
            let mut none = HitMap::default();
            render_radio_contents(buf, rect, state, &shown, false, theme, &mut none);
        }
    }
}

/// VFO `i`'s frame and title: `[-] 2 DSC 8M ● [x]`, right-aligned its type
/// (and the kHz when folded) and flags (`R` recording, `m` muted, `◂`/`▸`
/// out of span). A disabled VFO's title is dim. Also the column of the
/// `[x]` within the block.
fn vfo_block<'a>(
    state: &AppState,
    i: usize,
    focused: bool,
    theme: &Theme,
    width: u16,
) -> (Block<'a>, u16) {
    let r = &state.radio;
    let v = &r.vfos()[i];
    let border = theme.border_style(focused);
    let text = if v.enabled {
        Style::default().fg(theme.text)
    } else {
        theme.dim_style()
    };
    let glyph = fold_glyph(state, crate::ui::panel::Slot::Vfo(i), v.collapsed);
    let active = if i == r.active_index() && r.vfos().len() > 1 {
        " ●"
    } else {
        ""
    };
    let job = if v.job.is_some() { " (job)" } else { "" };
    let name = format!("{} {}{job}{active} ", i + 1, v.name);
    let check = if v.enabled { "[x]" } else { "[ ]" };
    let mut right = v.vfo_type.clone();
    if v.collapsed {
        right = format!("{:.1} {right}", v.frequency_hz as f64 / 1000.0);
    }
    let mut flags = String::new();
    if v.recording {
        flags.push('R');
    }
    if v.muted {
        flags.push('m');
    }
    if v.job.is_some() {
        flags.push('J');
    } else if state.schedule.scheduler.current_on(&v.name).is_some() {
        flags.push('S');
    }
    let center = state.center_hz();
    if !v.audible_in(center, state.display_span_hz()) {
        flags.push(if v.frequency_hz < center {
            '◂'
        } else {
            '▸'
        });
    }
    if !flags.is_empty() {
        right = format!("{right} {flags}");
    }
    // `─` or the corner, the glyph, a blank, the name, the checkbox.
    let enable_x = 5 + name.chars().count() as u16;
    let left_w = enable_x + 3;
    let fits_right = left_w + 2 + (right.chars().count() as u16) < width;
    let title = Line::from(vec![
        Span::styled(if v.collapsed { "─" } else { "" }, border),
        Span::styled(format!("{glyph} {name}"), text),
        Span::styled(check, text),
    ]);
    let mut block = Block::default()
        .borders(if v.collapsed {
            Borders::TOP
        } else {
            Borders::ALL
        })
        .border_style(border)
        .title(title);
    if fits_right {
        block = block.title(Line::from(Span::styled(right, text)).right_aligned());
    }
    (block, enable_x)
}

/// Render a VFO block's rows for `radio`'s active VFO. Each field is drawn
/// in its idle/selected/editing style when `live` (the active VFO's block);
/// the frequency shows the digit cursor only while that field is being
/// edited.
fn render_radio_contents(
    buf: &mut Buffer,
    area: ratatui::layout::Rect,
    state: &AppState,
    radio: &RadioModule,
    live: bool,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let inner = Block::default().borders(Borders::ALL).inner(area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let v = radio.active();
    let cur = radio.field();
    let editing = live && radio.is_editing();
    let fstyle = |f: RadioField| theme.field_style(live && cur == f, editing && cur == f);
    let rows = radio.field_rows();
    let fields: Vec<RadioField> = rows.iter().map(|(f, _)| *f).collect();
    let row_of = |f: RadioField| radio.field_span(f).0;

    // Clickable rows: each visible field's rows in `visible_fields()` order
    // (the order drawn below).
    let mut y = 0u16;
    for (f, n) in &rows {
        for row in y..y + n {
            if row < inner.height {
                hits.push(
                    ratatui::layout::Rect::new(inner.x, inner.y + row, inner.width, 1),
                    HitTarget::Radio(*f),
                );
            }
        }
        y += n;
    }

    let mut lines: Vec<Line<'static>> = Vec::new();
    if fields.contains(&RadioField::Manage) {
        let line = manage_line(radio, fstyle(RadioField::Manage), live, theme);
        let y = row_of(RadioField::Manage);
        if y < inner.height {
            record_spans(hits, inner.x, inner.y + y, inner.width, &line);
        }
        lines.push(untag(&line));
    }
    let freq_line = frequency_line(
        radio.freq(),
        fstyle(RadioField::Frequency),
        editing && cur == RadioField::Frequency,
        theme,
    );
    let y = row_of(RadioField::Frequency);
    if y < inner.height {
        record_spans(hits, inner.x, inner.y + y, inner.width, &freq_line);
    }
    lines.push(untag(&freq_line));
    lines.push(Line::from(Span::styled(
        format!("Type: {}", radio.type_label()),
        fstyle(RadioField::Type),
    )));
    // The type's own rows, built from its schema (spec 13.3).
    let settings = v.type_settings();
    for (i, f) in radio.setting_fields().iter().enumerate() {
        let field = RadioField::Setting(i as u8);
        if let Some((options, cols)) = f.radio_options() {
            let y0 = row_of(field);
            let rows = radio_button_rows(i as u8, options, cols, f.value(&settings), fstyle(field));
            for (r, line) in rows.into_iter().enumerate() {
                let y = y0 + r as u16;
                if y < inner.height {
                    record_spans(hits, inner.x, inner.y + y, inner.width, &line);
                }
                lines.push(untag(&line));
            }
            continue;
        }
        let text = match f.kind {
            // A folder keeps its end visible.
            crate::vfo::types::FieldKind::Path => {
                let room = (inner.width as usize).saturating_sub(f.label.chars().count() + 2);
                format!(
                    "{}: {}",
                    f.label,
                    fit_start(&f.display(f.value(&settings)), room)
                )
            }
            _ => crate::ui::schema_form::row_text(f, f.value(&settings)),
        };
        // ALE's span with the channels it holds (`Span: 1000 kHz (5 channels)`)
        let text = if radio.is_ale() && f.key == crate::vfo::types::ale::SPAN_KHZ {
            match crate::vfo::types::ale::channels(&settings).len() {
                1 => format!("{text} (1 channel)"),
                n => format!("{text} ({n} channels)"),
            }
        } else {
            text
        };
        lines.push(Line::from(Span::styled(
            text,
            fstyle(RadioField::Setting(i as u8)),
        )));
    }
    if fields.contains(&RadioField::Networks) {
        let room = (inner.width as usize).saturating_sub("Networks: ".len());
        lines.push(Line::from(Span::styled(
            format!(
                "Networks: {}",
                networks_text(&state.ale_vfo_networks(&settings), room)
            ),
            fstyle(RadioField::Networks),
        )));
    }
    let step = step_line(v.step_hz(), fstyle(RadioField::Step));
    let y = row_of(RadioField::Step);
    if y < inner.height {
        record_spans(hits, inner.x, inner.y + y, inner.width, &step);
    }
    lines.push(untag(&step));
    if radio.has_audio() {
        lines.push(Line::from(Span::styled(
            format!("Audio: {}", audio_label(v)),
            fstyle(RadioField::Audio),
        )));
        let vol = volume_line(v.volume, fstyle(RadioField::Volume));
        let y = row_of(RadioField::Volume);
        if y < inner.height {
            record_spans(hits, inner.x, inner.y + y, inner.width, &vol);
        }
        lines.push(untag(&vol));
        lines.push(Line::from(Span::styled(
            if v.muted {
                "[x] Mute VFO"
            } else {
                "[ ] Mute VFO"
            },
            fstyle(RadioField::Mute),
        )));
    }
    // Recorder: type, file-name template, folder, then the button with the
    // live state.
    let w = inner.width as usize;
    // Recording outputs (spec 13.6): the type's native output, the
    // baseband, and whether the baseband is minimized.
    let check = |on: bool| if on { "[x]" } else { "[ ]" };
    let native = v.type_def().map(|t| t.native_token()).unwrap_or("native");
    let native_row = if radio.native_always_on() {
        format!("Rec: [x] Native ({native}, always)")
    } else {
        format!("Rec: {} Native ({native})", check(v.rec.native))
    };
    lines.push(Line::from(Span::styled(
        native_row,
        fstyle(RadioField::RecNative),
    )));
    lines.push(Line::from(Span::styled(
        format!("     {} Baseband", check(v.rec.baseband)),
        fstyle(RadioField::RecBaseband),
    )));
    lines.push(Line::from(Span::styled(
        format!("     {} Minimize baseband", check(v.rec.minimize)),
        fstyle(RadioField::RecMinimize),
    )));
    lines.push(Line::from(Span::styled(
        fit_end(&format!("Name: {}", v.rec_template), w),
        fstyle(RadioField::RecName),
    )));
    // a scheduled job's own folder while it records here (spec 57)
    let dir_line = match &v.rec_dir {
        Some(d) => format!("Job: {}", fit_start(d, w.saturating_sub(5))),
        None => format!(
            "Dir: {}",
            fit_start(state.rec_dir_of(&v.vfo_type), w.saturating_sub(5))
        ),
    };
    lines.push(Line::from(Span::styled(
        dir_line,
        fstyle(RadioField::RecDir),
    )));
    lines.push(record_button_line(
        state,
        v,
        live,
        fstyle(RadioField::Record),
        theme,
        w,
    ));
    if fields.contains(&RadioField::AddVfo) {
        let style = if radio.can_add() {
            fstyle(RadioField::AddVfo)
        } else {
            theme.dim_style()
        };
        lines.push(Line::from(Span::styled("[Add VFO]", style)));
    }
    Paragraph::new(lines).render(inner, buf);
}

/// The `Manage` row: `[x] On`, then `[Rename] [Remove]` but for Master;
/// the button under the cursor is reversed while the row is selected.
fn manage_line(radio: &RadioModule, style: Style, live: bool, theme: &Theme) -> Vec<Tagged> {
    let on = if radio.active().enabled {
        "[x] On"
    } else {
        "[ ] On"
    };
    let labels = [on, "[Rename]", "[Remove]"];
    let selected = live && radio.field() == RadioField::Manage;
    let mut spans = Vec::new();
    for (b, &k) in radio.manage_kinds().iter().enumerate() {
        let label = labels[k];
        if b > 0 {
            spans.push((Span::styled(" ", style), None));
        }
        let st = if selected && b == radio.manage_button() {
            style.add_modifier(ratatui::style::Modifier::REVERSED)
        } else if b == 0 {
            style
        } else {
            Style::default().fg(theme.field_idle)
        };
        spans.push((
            Span::styled(label.to_string(), st),
            Some(HitTarget::VfoManage(b as u8)),
        ));
    }
    spans
}

/// A choice as rows of radio buttons, `cols` to a row (spec 59.7):
/// `(•) NFM ( ) WFM ( ) AM`, the labels padded so the columns line up;
/// each button clickable.
fn radio_button_rows(
    setting: u8,
    options: &[crate::vfo::types::schema::ChoiceOption],
    cols: usize,
    value: &serde_json::Value,
    style: Style,
) -> Vec<Vec<Tagged>> {
    let width = options
        .iter()
        .map(|o| o.label.chars().count())
        .max()
        .unwrap_or(0);
    let row_target = Some(HitTarget::Radio(RadioField::Setting(setting)));
    options
        .chunks(cols.max(1))
        .enumerate()
        .map(|(r, chunk)| {
            let mut spans: Vec<Tagged> = Vec::new();
            for (c, o) in chunk.iter().enumerate() {
                if c > 0 {
                    spans.push((Span::styled(" ", style), row_target));
                }
                let mark = if &o.value == value { "(•)" } else { "( )" };
                let opt = (r * cols + c) as u8;
                spans.push((
                    Span::styled(format!("{mark} {:<width$}", o.label), style),
                    Some(HitTarget::RadioOption(setting, opt)),
                ));
            }
            spans
        })
        .collect()
}

/// `Step: [◂ 1 kHz ▸]`, the arrows clickable.
fn step_line(hz: u64, style: Style) -> Vec<Tagged> {
    let field = Some(HitTarget::Radio(RadioField::Step));
    vec![
        (Span::styled("Step: [", style), field),
        (
            Span::styled("◂", style),
            Some(HitTarget::VfoTuneStep(false)),
        ),
        (Span::styled(format!(" {} ", step_label(hz)), style), field),
        (Span::styled("▸", style), Some(HitTarget::VfoTuneStep(true))),
        (Span::styled("]", style), field),
    ]
}

/// A step as `100 Hz`, `1 kHz`, `6.25 kHz`, `8.33 kHz`.
pub fn step_label(hz: u64) -> String {
    if hz < 1000 {
        format!("{hz} Hz")
    } else {
        let s = format!("{:.3}", hz as f64 / 1e3);
        format!("{} kHz", s.trim_end_matches('0').trim_end_matches('.'))
    }
}

/// `Volume: [◂ 80% ▸]`, the arrows clickable.
fn volume_line(volume: f32, style: Style) -> Vec<Tagged> {
    let field = Some(HitTarget::Radio(RadioField::Volume));
    vec![
        (Span::styled("Volume: [", style), field),
        (
            Span::styled("◂", style),
            Some(HitTarget::VfoVolumeStep(false)),
        ),
        (
            Span::styled(format!(" {:>3}% ", (volume * 100.0).round() as u32), style),
            field,
        ),
        (
            Span::styled("▸", style),
            Some(HitTarget::VfoVolumeStep(true)),
        ),
        (Span::styled("]", style), field),
    ]
}

/// Every enabled VFO for the spectrum's markers and names, when there are
/// several (1.0.0, spec 37.4).
fn spectrum_vfos(state: &AppState) -> Vec<crate::ui::spectrum::SpecVfo> {
    let r = &state.radio;
    if r.vfos().len() < 2 {
        return Vec::new();
    }
    r.vfos()
        .iter()
        .enumerate()
        .filter(|(_, v)| v.enabled)
        .map(|(i, v)| crate::ui::spectrum::SpecVfo {
            index: i,
            hz: v.frequency_hz as f64,
            name: v.name.clone(),
            active: i == r.active_index(),
        })
        .collect()
}

/// The bookmark strip over the spectrum, with its `Rows:` stepper.
fn render_bookmark_strip(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let items = state.strip_items();
    let win = state.main_window();
    let strip = crate::ui::bookmark_strip::StripView {
        items: &items,
        center_hz: win.center_hz,
        span_hz: win.span_hz,
        rows: state.bookmarks.strip_rows,
        title: strip_title(state),
    };
    for (rect, (l, i)) in
        crate::ui::bookmark_strip::render_strip(&strip, area, theme, frame.buffer_mut())
    {
        hits.push(rect, HitTarget::StripLabel(l, i));
    }
    render_strip_rows(frame, area, state, theme, hits);
}

/// The strip's rows stepper in its top border after the title's time, as
/// the Bookmarks page's "Strip rows": `◂` and `▸` step it, the wheel over
/// it too.
fn render_strip_rows(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    let label = "Rows:";
    let value = format!("[◂ {} ▸]", state.bookmarks.strip_rows);
    let w = (label.chars().count() + value.chars().count()) as u16;
    let title_w = strip_title(state).chars().count() as u16;
    // ratatui draws the title from the second column; two blanks after it.
    if area.height == 0 || area.width < w + title_w + 4 {
        return;
    }
    let x = area.x + 1 + title_w + 2;
    let st = theme.field_style(false, false);
    let buf = frame.buffer_mut();
    buf.set_string(x, area.y, label, st);
    let vx = x + label.chars().count() as u16;
    buf.set_string(vx, area.y, &value, st);
    let vw = value.chars().count() as u16;
    let rect = |x, w| ratatui::layout::Rect::new(x, area.y, w, 1);
    hits.push(rect(x, vx - x + 2), HitTarget::StripRows(-1));
    hits.push(rect(vx + 2, vw - 4), HitTarget::StripRows(0));
    hits.push(rect(vx + vw - 2, 2), HitTarget::StripRows(1));
}

/// The bookmark strip title: the UTC clock (on-air times are UTC) and the
/// local time when it is known.
fn strip_title(state: &AppState) -> String {
    match state.local_hhmm {
        Some(l) => format!(
            "Bookmarks  UTC {}, Local: {}",
            state.utc.label(),
            crate::bookmarks::model::hhmm_label(l)
        ),
        None => format!("Bookmarks  UTC {}", state.utc.label()),
    }
}

/// `s` cut to `w` columns with a trailing ellipsis.
fn fit_end(s: &str, w: usize) -> String {
    if s.chars().count() <= w {
        return s.to_string();
    }
    let mut out: String = s.chars().take(w.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// `s` cut to its last `w` columns with a leading ellipsis (paths: the end
/// is the informative part).
fn fit_start(s: &str, w: usize) -> String {
    let n = s.chars().count();
    if n <= w {
        return s.to_string();
    }
    let tail: String = s.chars().skip(n - w.saturating_sub(1)).collect();
    format!("…{tail}")
}

/// The [Record]/[Stop] button and what the recorder is doing.
fn record_button_line(
    state: &AppState,
    v: &crate::vfo::model::Vfo,
    live: bool,
    style: Style,
    theme: &Theme,
    w: usize,
) -> Line<'static> {
    if !v.recording {
        let mut spans = vec![Span::styled("[Record]".to_string(), style)];
        if live && let Some(e) = &state.rec_error {
            spans.push(Span::styled(
                fit_end(&format!(" {e}"), w.saturating_sub(8)),
                Style::default().fg(theme.accent),
            ));
        }
        return Line::from(spans);
    }
    // A VFO that is not active shows its own (parked) status.
    let view = if live {
        state.rec_view.as_ref()
    } else {
        state.parked.rec_view(&v.name)
    };
    let status = match view {
        Some(r) => {
            let t = r.seconds as u64;
            let mut s = format!(
                " REC {:02}:{:02}:{:02} {}",
                t / 3600,
                t / 60 % 60,
                t % 60,
                size_label(r.bytes)
            );
            if r.dropped > 0 {
                s.push_str(" drops!");
            }
            s
        }
        None if !live => " REC".to_string(),
        None if state.run == RunState::Running => " starting".to_string(),
        None => " waits for Start".to_string(),
    };
    Line::from(vec![
        Span::styled("[Stop]".to_string(), style),
        Span::styled(
            fit_end(&status, w.saturating_sub(6)),
            Style::default()
                .fg(theme.accent)
                .add_modifier(ratatui::style::Modifier::BOLD),
        ),
    ])
}

/// Byte count as KB/MB/GB (decimal, like file managers).
pub(crate) fn size_label(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.2} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} kB", b / 1e3)
    }
}

/// Human label for a VFO's audio output: the device/sink name or "Default".
/// Resolves the stored canonical string (e.g. strips the `pw:` prefix).
fn audio_label(v: &crate::vfo::model::Vfo) -> String {
    crate::engine::audio_target::AudioTarget::from_stored(v.audio_device.as_deref()).label()
}

/// Render the whole left panel as a vertically-scrollable column. Draws the
/// three module blocks into an off-screen buffer sized to the full content
/// height, then blits the slice `[state.left_scroll, +viewport)` into `area`,
/// drawing a scrollbar when the content overflows.
fn render_left_panel(
    frame: &mut Frame,
    area: ratatui::layout::Rect,
    state: &AppState,
    theme: &Theme,
    hits: &mut HitMap,
) {
    use crate::ui::panel::{module_heights, module_starts};
    use ratatui::widgets::{Scrollbar, ScrollbarOrientation, ScrollbarState};

    hits.left_panel = area;
    if area.width == 0 || area.height == 0 {
        return;
    }
    let heights = module_heights(state);
    let starts = module_starts(&heights);
    let content_h = heights
        .iter()
        .copied()
        .fold(0u16, |a, h| a.saturating_add(h));
    let viewport = area.height;
    let offset = crate::ui::scroll::clamp_offset(state.left_scroll, content_h, viewport);
    let overflow = crate::ui::scroll::needs_scrollbar(content_h, viewport);

    // The content column is narrower by one when a scrollbar is shown.
    let content_w = if overflow {
        area.width.saturating_sub(1)
    } else {
        area.width
    };

    // Off-screen buffer covering the full virtual content height.
    let virt = ratatui::layout::Rect::new(0, 0, content_w, content_h.max(1));
    let mut vbuf = Buffer::empty(virt);

    let focus = state.nav.focus;
    let regions = state.nav.order;
    let collapsed = regions.map(|f| crate::ui::panel::is_collapsed(state, f));
    let titles: Vec<String> = regions
        .iter()
        .zip(collapsed)
        .map(|(f, c)| module_title(state, *f, c))
        .collect();
    let focused = regions.map(|r| focus == r);
    // Hit regions in virtual (content) coordinates; mapped on screen below.
    let mut vhits = HitMap::default();
    for i in 0..regions.len() {
        let rect = ratatui::layout::Rect::new(0, starts[i], content_w, heights[i]);
        if state.arrange.is_some() {
            // spec 55: a title line each, ▲ ▼ at its end
            let glyph = fold_glyph(state, crate::ui::panel::Slot::Module(regions[i]), true);
            module_block(&titles[i], &glyph, focused[i], true, theme).render(rect, &mut vbuf);
            vhits.push(rect, HitTarget::ModuleHeader(regions[i]));
            if content_w >= 8 {
                let x = content_w - 6;
                let style = if focused[i] {
                    theme.field_style(true, false)
                } else {
                    theme.text_style()
                };
                vbuf.set_string(x, starts[i], " ▲ ▼ ", style);
                vhits.push(
                    ratatui::layout::Rect::new(x, starts[i], 2, 1),
                    HitTarget::ArrangeMove(regions[i], true),
                );
                vhits.push(
                    ratatui::layout::Rect::new(x + 2, starts[i], 2, 1),
                    HitTarget::ArrangeMove(regions[i], false),
                );
            }
            continue;
        }
        if regions[i] == Focus::Radio {
            render_vfo_blocks(&mut vbuf, rect, state, theme, &mut vhits);
            continue;
        }
        let glyph = fold_glyph(
            state,
            crate::ui::panel::Slot::Module(regions[i]),
            collapsed[i],
        );
        module_block(&titles[i], &glyph, focused[i], collapsed[i], theme).render(rect, &mut vbuf);
        // Whole module (focus), header row (focus), and the `[+]`/`[-]`
        // glyph drawn by `module_block` at the title start (collapse).
        vhits.push(rect, HitTarget::ModuleBody(regions[i]));
        vhits.push(
            ratatui::layout::Rect::new(0, starts[i], content_w, 1),
            HitTarget::ModuleHeader(regions[i]),
        );
        vhits.push(
            ratatui::layout::Rect::new(1, starts[i], 3, 1),
            HitTarget::ModuleCollapse(regions[i]),
        );
        if regions[i] == Focus::Bookmarks {
            // after `[-] Bookmarks `
            vhits.push(
                ratatui::layout::Rect::new(BOOKMARKS_ENABLE_X, starts[i], 3, 1),
                HitTarget::BookmarksEnable,
            );
        }
        if regions[i] == Focus::Stations {
            // after `[-] Stations `
            vhits.push(
                ratatui::layout::Rect::new(STATIONS_ENABLE_X, starts[i], 3, 1),
                HitTarget::StationsEnable,
            );
        }
        if !collapsed[i] {
            match regions[i] {
                Focus::Source => render_source_contents(
                    &mut vbuf,
                    rect,
                    &state.source,
                    state.run == RunState::Running,
                    focus == Focus::Source,
                    theme,
                    &mut vhits,
                ),
                Focus::Stations => crate::ui::stations_view::render_stations_contents(
                    &mut vbuf,
                    rect,
                    state,
                    focus == Focus::Stations,
                    theme,
                    &mut vhits,
                ),
                Focus::Bandplan => crate::ui::bandplan_view::render_bandplan_contents(
                    &mut vbuf,
                    rect,
                    state,
                    focus == Focus::Bandplan,
                    theme,
                    &mut vhits,
                ),
                Focus::Report => crate::ui::report_view::render_report_contents(
                    &mut vbuf,
                    rect,
                    state,
                    focus == Focus::Report,
                    theme,
                    &mut vhits,
                ),
                Focus::Schedule => crate::ui::schedule_view::render_schedule_contents(
                    &mut vbuf,
                    rect,
                    state,
                    focus == Focus::Schedule,
                    theme,
                    &mut vhits,
                ),
                Focus::Bookmarks => crate::ui::bookmark_view::render_bookmarks_contents(
                    &mut vbuf,
                    rect,
                    &state.bookmarks,
                    state.utc,
                    focus == Focus::Bookmarks,
                    theme,
                    &mut vhits,
                ),
                // drawn above; not in the panel
                Focus::Radio | Focus::Global | Focus::WorkArea => {}
            }
        }
    }

    // Map the virtual hit regions onto the visible slice of the viewport.
    let visible_end = offset.saturating_add(viewport).min(content_h);
    for (r, t) in vhits.regions() {
        let top = r.y.max(offset);
        let bottom = r.y.saturating_add(r.height).min(visible_end);
        let w = r.width.min(content_w.saturating_sub(r.x));
        if bottom > top {
            hits.push(
                ratatui::layout::Rect::new(area.x + r.x, area.y + (top - offset), w, bottom - top),
                *t,
            );
        }
    }

    // Blit the visible slice into the on-screen area.
    let buf = frame.buffer_mut();
    for row in 0..viewport.min(content_h) {
        let src_y = offset + row;
        if src_y >= content_h {
            break;
        }
        for x in 0..content_w {
            let src = vbuf[(x, src_y)].clone();
            let dx = area.x + x;
            let dy = area.y + row;
            buf[(dx, dy)] = src;
        }
    }

    // Scrollbar on the panel's right edge when content overflows.
    if overflow {
        let mut sb_state = ScrollbarState::new(content_h as usize)
            .viewport_content_length(viewport as usize)
            .position(offset as usize);
        StatefulWidget::render(
            Scrollbar::new(ScrollbarOrientation::VerticalRight)
                .begin_symbol(Some("▲"))
                .end_symbol(Some("▼")),
            area,
            frame.buffer_mut(),
            &mut sb_state,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::nav::NavKey;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    /// Render `state` to a fixed-size buffer and return it as one string per
    /// row joined by newlines, for substring assertions.
    fn render_to_string(state: &AppState) -> String {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, state)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    fn bg_of(state: &AppState) -> Vec<ratatui::style::Color> {
        let mut terminal = Terminal::new(TestBackend::new(120, 40)).unwrap();
        terminal.draw(|f| render(f, state)).unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.bg)
            .collect()
    }

    #[test]
    fn the_theme_background_fills_every_unset_cell() {
        use ratatui::style::Color;
        let mut s = AppState::with_mock_source();
        assert!(
            bg_of(&s).contains(&Color::Reset),
            "the terminal's own background by default"
        );
        // a white-background theme
        let mut spec =
            crate::ui::theme_spec::ThemeSpec::from_json(crate::ui::theme::EMBEDDED_DEFAULT)
                .unwrap();
        spec.name = "White".into();
        spec.background = "#FFFFFF".into();
        s.set_theme_registry(crate::ui::theme::ThemeRegistry::from_themes(vec![
            spec.to_theme().unwrap(),
        ]));
        let white = bg_of(&s);
        assert!(white.contains(&Color::Rgb(255, 255, 255)));
        // transparent: the terminal's own background is left alone
        spec.name = "Clear".into();
        spec.background = "transparent".into();
        s.set_theme_registry(crate::ui::theme::ThemeRegistry::from_themes(vec![
            spec.to_theme().unwrap(),
        ]));
        assert!(bg_of(&s).contains(&Color::Reset));
    }

    #[test]
    fn a_wfm_vfo_shows_its_rds_lines_and_log() {
        use crate::rds::{RdsEvent, RdsInfo, RdsReport};
        let mut s = AppState::with_mock_source();
        s.radio.set_mode(crate::vfo::model::Mode::Wfm);
        s.radio.active_mut_freq(102_600_000);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.run = crate::app::RunState::Running;
        let info = RdsInfo {
            pi: Some(0x5201),
            ps: "LRT RAD".into(),
            pty: 1,
            rt: "Žinios kas valandą".into(),
            song: Some(("Foje".into(), "Laikas".into())),
            af: vec![99_100, 102_600],
            synced: true,
            quality: 0.98,
            ..RdsInfo::default()
        };
        let t = 1_797_000_000.0;
        s.rds_receive(
            vec![crate::vfo::types::DataItem::Rds(Box::new(RdsReport {
                info,
                events: vec![
                    (t, RdsEvent::Pi(0x5201)),
                    (t + 1.0, RdsEvent::Ps("LRT RAD".into())),
                    (t + 9.0, RdsEvent::Rt("Žinios kas valandą".into())),
                ],
                stereo: true,
                freq_hz: 0,
            }))],
            t + 9.0,
        );
        let screen = render_to_string(&s);
        assert!(screen.contains("LRT RAD  PI 5201 · News"), "{screen}");
        assert!(screen.contains("RDS 98%"), "{screen}");
        assert!(screen.contains("RT Žinios kas valandą"), "{screen}");
        assert!(screen.contains("♪ Foje — Laikas"), "{screen}");
        assert!(screen.contains("AF 99.1"), "{screen}");
        assert!(screen.contains("RDS log 102.6 MHz"), "{screen}");
        assert!(screen.contains("# LRT RAD"), "{screen}");
        // 6.1: the window's actions are function keys at the bottom, as the
        // decoder views' bars
        assert!(
            !screen.contains("[Scan band]"),
            "no button row above any more"
        );
        let bar = screen
            .lines()
            .rev()
            .find(|l| l.contains("1Help"))
            .unwrap_or("")
            .to_string();
        for b in [
            "1Help", "2Save", "3View", "4Scan", "5Copy", "6NextAF", "7Search",
        ] {
            assert!(bar.contains(b), "{b}: {bar}");
        }
        s.rds_fkey(3);
        assert_eq!(s.rds_ui.pane, crate::rds_regulars_app::RdsPane::Regulars);
        let screen = render_to_string(&s);
        assert!(screen.contains("Regulars:"), "{screen}");
        for b in ["5Tune", "6Sort", "7Show", "8Period"] {
            assert!(screen.contains(b), "{b}: {screen}");
        }
        s.rds_fkey(4);
        assert!(s.fm_scanning());
        let screen = render_to_string(&s);
        assert!(screen.contains("4Stop"), "{screen}");
        s.rds_fkey(4);
        assert!(!s.fm_scanning());
    }

    #[test]
    fn shows_global_controls_and_module_labels() {
        let s = AppState::default();
        let screen = render_to_string(&s);
        assert!(screen.contains("Start"), "start/stop control visible");
        assert!(screen.contains("Source"), "source module visible");
        assert!(
            screen.contains("[-] 1 Master [x]"),
            "the VFO's block visible"
        );
        assert!(screen.contains("Bookmarks"), "bookmarks module visible");
        assert!(screen.contains("Center"), "center/free control visible");
    }

    #[test]
    fn folded_modules_summarize_their_state_in_the_title() {
        let mut s = AppState::default();
        // folded, so the modules below it fit the screen
        s.nav.collapsed.stations = true;
        let screen = render_to_string(&s);
        for plain in ["[-] Source─", "[-] 1 Master [x]", "[-] Bookmarks [x]─"] {
            assert!(screen.contains(plain), "{plain:?} unfolded:\n{screen}");
        }
        // Master folded, so Schedule below fits too.
        s.radio.set_collapsed(0, true);
        let screen = render_to_string(&s);
        for plain in ["[+] Stations [x]", "[-] Schedule─"] {
            assert!(screen.contains(plain), "{plain:?}:\n{screen}");
        }
        s.nav.collapsed.source = true;
        s.radio.set_collapsed(0, true);
        s.nav.collapsed.bookmarks = true;
        s.nav.collapsed.schedule = true;
        s.schedule.scheduler.enabled = false;
        s.bookmarks
            .replace_store(crate::bookmarks::model::BookmarkStore {
                lists: vec![crate::bookmarks::model::BookmarkList {
                    name: "Utility".into(),
                    ..Default::default()
                }],
                ..Default::default()
            });
        let screen = render_to_string(&s);
        for folded in [
            "[+] Source [SoapySDR]",
            "─[+] 1 Master [x]",
            "[+] Bookmarks [x] [Utility]",
            "[+] Schedule [Off]",
        ] {
            assert!(screen.contains(folded), "{folded:?} folded:\n{screen}");
        }
        s.source.kind = SourceKind::File;
        s.schedule.scheduler.enabled = true;
        let screen = render_to_string(&s);
        assert!(screen.contains("[+] Source [File]"), "{screen}");
        assert!(screen.contains("[+] Schedule [On]"), "{screen}");
    }

    #[test]
    fn status_bar_reflects_source_and_run_state() {
        // Stopped with a selected device: shows the device label + "Stopped".
        let mut s = AppState::with_mock_source();
        s.source.set_devices(vec![crate::source::DeviceInfo {
            label: "RSPduo Master".to_string(),
            args: "driver=sdrplay,mode=MA".to_string(),
        }]);
        let screen = render_to_string(&s);
        assert!(
            screen.contains("RSPduo Master"),
            "status bar names the selected device"
        );
        assert!(
            screen.contains("Stopped"),
            "status bar shows the stopped run state"
        );

        // Running: shows "Running".
        s.run = RunState::Running;
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Running"),
            "status bar shows the running state"
        );
    }

    /// Foreground color of the first cell of `needle` on the screen.
    fn fg_at_needle(state: &AppState, needle: &str) -> Option<ratatui::style::Color> {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, state)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        for y in 0..buffer.area.height {
            let row: Vec<&str> = (0..buffer.area.width)
                .map(|x| buffer[(x, y)].symbol())
                .collect();
            let line: String = row.concat();
            if let Some(byte) = line.find(needle) {
                // Status bar is ASCII up to the run label, so byte == column.
                let col = line[..byte].chars().count() as u16;
                return buffer[(col, y)].style().fg;
            }
        }
        None
    }

    #[test]
    fn status_bar_run_state_uses_text_when_running_dim_when_stopped() {
        let mut s = AppState::default();
        let theme = s.theme();
        assert_ne!(theme.text, theme.dim, "test needs distinct roles");
        assert_eq!(fg_at_needle(&s, "Stopped"), Some(theme.dim));
        s.run = RunState::Running;
        assert_eq!(fg_at_needle(&s, "Running"), Some(theme.text));
        // The rest of the status bar stays dim.
        assert_eq!(fg_at_needle(&s, "ShellSDR  |"), Some(theme.dim));
    }

    #[test]
    fn status_bar_shows_no_source_when_none_selected() {
        let mut s = AppState::default();
        s.source.set_devices(vec![]);
        let screen = render_to_string(&s);
        assert!(
            screen.contains("No source"),
            "status bar shows no source when nothing is selectable"
        );
    }

    #[test]
    fn open_popup_overlays_its_items_on_screen() {
        use crate::ui::nav::Focus;
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Radio;
        s.radio.pick_radio(0, 2); // AM
        s.radio.select_field(crate::vfo::radio::RadioField::AM_AGC);
        s.open_popup_for_focus();
        let screen = render_to_string(&s);
        // The popup title and a couple of options are visible.
        assert!(screen.contains("AM AGC"), "popup title drawn");
        assert!(screen.contains("Carrier"), "an option drawn in the popup");
        assert!(screen.contains("Off"), "another option drawn");
    }

    #[test]
    fn global_controls_title_shows_program_name_and_version() {
        let screen = render_to_string(&AppState::default());
        let expected = format!("Global Controls - ShellSDR v{}", env!("CARGO_PKG_VERSION"));
        assert!(screen.contains(&expected), "title is {expected:?}");
    }

    #[test]
    fn spectrum_title_shows_db_range_and_mode() {
        let s = AppState {
            spectrum_on: true,
            ..AppState::default()
        };
        let screen = render_to_string(&s);
        assert!(screen.contains("dB"), "spectrum title shows the dB window");
        assert!(screen.contains("auto"), "shows auto-range mode by default");
    }

    #[test]
    fn spectrum_region_shows_off_idle_and_live_states() {
        // OFF when disabled.
        let mut s = AppState {
            spectrum_on: false,
            ..AppState::default()
        };
        assert!(render_to_string(&s).contains("OFF"));

        // Idle note when enabled but no frame yet.
        s.spectrum_on = true;
        s.spectrum.clear();
        assert!(
            render_to_string(&s).contains("waiting"),
            "idle note before first frame"
        );

        // A live frame renders without panicking and draws the ruler (MHz).
        s.spectrum = vec![-70.0; 4096];
        s.spectrum[2048] = 0.0; // DC spike
        s.spectrum_span_hz = 2_000_000.0;
        let screen = render_to_string(&s);
        assert!(screen.contains('M'), "frequency ruler shows MHz ticks");
    }

    #[test]
    fn waterfall_region_shows_off_idle_and_live() {
        // OFF when disabled.
        let s = AppState {
            waterfall_on: false,
            ..AppState::default()
        };
        assert!(render_to_string(&s).contains("OFF"));

        // Idle when enabled but empty history.
        let mut s = AppState::default();
        assert!(s.waterfall_on);
        assert!(s.waterfall.is_empty());
        assert!(
            render_to_string(&s).contains("waiting"),
            "idle note before any frames"
        );

        // Live: push frames and confirm it renders without panicking.
        for _ in 0..8 {
            s.waterfall.push(vec![-50.0; 4096]);
        }
        let _ = render_to_string(&s); // must not panic
        assert!(!s.waterfall.is_empty());
    }

    #[test]
    fn spectrum_and_waterfall_show_off_when_disabled() {
        let s = AppState {
            spectrum_on: false,
            waterfall_on: false,
            ..AppState::default()
        };
        let screen = render_to_string(&s);
        // Two OFF notes (spectrum + waterfall).
        let count = screen.matches("OFF").count();
        assert!(
            count >= 2,
            "both disabled displays show OFF (found {count})"
        );
    }

    #[test]
    fn collapsed_module_shows_plus_glyph() {
        let mut s = AppState {
            nav: crate::ui::nav::NavState {
                focus: Focus::Source,
                ..crate::ui::nav::NavState::default()
            },
            ..AppState::default()
        };
        s.on_nav(NavKey::Collapse);
        let screen = render_to_string(&s);
        assert!(
            screen.contains("[+] Source"),
            "collapsed Source shows [+] glyph"
        );
    }

    #[test]
    fn a_window_shades_the_channel_of_master_alone_and_of_every_vfo() {
        use crate::remote::wire::Overlay;
        let bands = |s: &mut AppState| -> Vec<(String, f64, f64, bool)> {
            crate::ui::screen::prepare(s, ratatui::layout::Rect::new(0, 0, 160, 50));
            let (_, hits) = crate::ui::screen::render_offscreen(s, 160, 50);
            hits.overlays
                .iter()
                .find_map(|o| match o {
                    Overlay::Spectrum { vfos, .. } => Some(
                        vfos.iter()
                            .map(|v| (v.name.clone(), v.lo, v.hi, v.active))
                            .collect(),
                    ),
                    _ => None,
                })
                .expect("a spectrum overlay")
        };
        let mut s = AppState::with_mock_source();
        s.spectrum = vec![-90.0; 1024];
        let (lo, hi) = s.radio.active().channel_extent();
        assert!(hi > lo);
        // Master alone: its channel, no name (the terminal names none)
        assert_eq!(bands(&mut s), vec![(String::new(), lo, hi, true)]);
        // several: each with its name
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        let names: Vec<String> = bands(&mut s).into_iter().map(|b| b.0).collect();
        assert_eq!(names, ["Master", "Ship"]);
    }

    #[test]
    fn every_vfo_has_its_block_and_the_active_one_is_marked() {
        let mut s = AppState::default();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.set_enabled(1, false);
        s.radio.focus_vfo(0);
        s.radio.set_collapsed(1, true);
        let screen = render_to_string(&s);
        assert!(screen.contains("[-] 1 Master ● [x]"), "{screen}");
        assert!(screen.contains("[x] On"), "the Manage row: {screen}");
        assert!(screen.contains("Volume: [◂ 100% ▸]"), "{screen}");
        assert!(
            screen.contains("─[+] 2 Ship [ ]"),
            "folded, disabled: {screen}"
        );
        assert!(screen.contains("NFM"), "the type at the right: {screen}");
        // [Add VFO] is the last VFO block's: unfold Ship, it moves there.
        s.radio.set_collapsed(1, false);
        s.radio.set_collapsed(0, true);
        let screen = render_to_string(&s);
        let rows: Vec<&str> = screen.lines().collect();
        let at = |n: &str| rows.iter().position(|r| r.contains(n)).unwrap();
        assert!(at("[Add VFO]") > at("2 Ship"), "{screen}");
        assert!(screen.contains("[ ] On [Rename] [Remove]"), "{screen}");
    }

    #[test]
    fn a_click_on_another_vfo_makes_it_active() {
        let mut s = AppState::default();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.focus_vfo(0);
        s.radio.set_collapsed(0, true);
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut hits = HitMap::default();
        terminal.draw(|f| hits = render_with_hits(f, &s)).unwrap();
        let (x, y) = (0..40)
            .flat_map(|y| (0..30).map(move |x| (x, y)))
            .find(|&(x, y)| hits.hit(x, y) == Some(HitTarget::VfoBlock(1)))
            .expect("Ship's block");
        crate::ui::mouse::apply_mouse(
            &mut s,
            &hits,
            crate::ui::mouse::MouseInput {
                kind: crate::ui::mouse::MouseKind::LeftDown,
                col: x,
                row: y,
                ctrl: false,
                shift: false,
            },
        );
        assert_eq!(s.radio.active().name, "Ship");
        assert_eq!(s.nav.focus, Focus::Radio);
    }

    #[test]
    fn the_status_bar_shows_the_one_recording_file_or_the_count() {
        let mut s = AppState::default();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.sync_slots();
        s.radio.toggle_recording();
        s.rec_view = Some(crate::app::RecView {
            file: "ship.wav".into(),
            seconds: 1.0,
            bytes: 10,
            dropped: 0,
        });
        // Ship records, Master is active: Ship's file
        s.radio.focus_vfo(0);
        s.sync_slots();
        let last = |s: &AppState| render_to_string(s).lines().last().unwrap().to_string();
        assert!(last(&s).contains("REC ship.wav"), "{}", last(&s));
        s.radio.toggle_recording();
        let bar = last(&s);
        assert!(bar.contains("REC 2") && !bar.contains("ship.wav"), "{bar}");
    }

    #[test]
    fn a_click_on_a_vfo_name_in_the_spectrum_makes_it_active() {
        let mut s = AppState::with_mock_source();
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Ship", c, r).unwrap();
        s.radio.active_mut_freq(c + 300_000);
        s.radio.focus_vfo(0);
        s.spectrum = vec![-90.0; 256];
        let backend = TestBackend::new(140, 45);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut hits = HitMap::default();
        terminal.draw(|f| hits = render_with_hits(f, &s)).unwrap();
        // the label in the spectrum (right of the left panel)
        let (x, y) = (0..45)
            .flat_map(|y| (45..140).map(move |x| (x, y)))
            .find(|&(x, y)| hits.hit(x, y) == Some(HitTarget::VfoBlock(1)))
            .unwrap_or_else(|| panic!("Ship's label\n{}", render_to_string(&s)));
        crate::ui::mouse::apply_mouse(
            &mut s,
            &hits,
            crate::ui::mouse::MouseInput {
                kind: crate::ui::mouse::MouseKind::LeftDown,
                col: x,
                row: y,
                ctrl: false,
                shift: false,
            },
        );
        assert_eq!(s.radio.active().name, "Ship");
    }

    #[test]
    fn a_folded_module_is_one_line() {
        let mut s = AppState::default();
        s.nav.focus = Focus::Source;
        s.on_nav(NavKey::Collapse);
        s.nav.focus = Focus::Radio;
        s.on_nav(NavKey::Collapse);
        let screen = render_to_string(&s);
        let rows: Vec<&str> = screen.lines().collect();
        let at = |needle: &str| {
            rows.iter()
                .position(|r| r.contains(needle))
                .unwrap_or_else(|| panic!("{needle}\n{screen}"))
        };
        let source = at("─[+] Source");
        assert!(!rows[source].starts_with('┌'), "no frame: {}", rows[source]);
        assert_eq!(
            at("─[+] 1 Master"),
            source + 1,
            "the next module follows at once"
        );
        assert_eq!(at("┌[-] Bookmarks"), source + 2);
    }

    #[test]
    fn renders_without_panicking_on_small_area() {
        // Guard against layout math panics on tiny terminals.
        let s = AppState::default();
        let backend = TestBackend::new(20, 10);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &s)).unwrap();
    }

    #[test]
    fn source_view_shows_device_line_and_highlights_focused_field() {
        use crate::ui::nav::Focus;
        let mut s = AppState::with_mock_source();
        s.source.set_devices(vec![crate::source::DeviceInfo {
            label: "RSPduo Master".into(),
            args: "driver=sdrplay,mode=MA".into(),
        }]);
        s.nav.focus = Focus::Source;
        // Move the cursor onto Device.
        s.source.field_next();
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Device: RSPduo Master"),
            "source view names the selected device"
        );
    }

    #[test]
    fn soapy_source_view_shows_rsp_controls() {
        // Tall enough that the whole Source module fits without scrolling.
        let mut s = AppState::with_mock_source();
        let screen = render_scrolled(&mut s, 120, 60);
        assert!(screen.contains("SoapySDR"), "kind selector visible");
        assert!(
            screen.contains("Sample rate"),
            "sample rate control visible"
        );
        assert!(
            screen.contains("Decimation: None"),
            "decimation control visible\n{screen}"
        );
        assert!(screen.contains("Bandwidth"), "bandwidth control visible");
        assert!(screen.contains("IFGR"), "IFGR gain control visible");
        assert!(screen.contains("RFGR"), "RFGR gain control visible");
        assert!(screen.contains("AGC"), "AGC control visible\n{screen}");
    }

    #[test]
    fn decimation_line_shows_the_effective_rate() {
        let mut s = AppState::with_mock_source();
        s.source.set_decimation(8);
        let screen = render_scrolled(&mut s, 120, 60);
        assert!(
            screen.contains("Decimation: 8x (0.250 MHz)"),
            "ratio and resulting rate shown"
        );
    }

    #[test]
    fn the_dsc_status_box_has_a_row_for_every_dsc_vfo() {
        let mut s = AppState::with_mock_source();
        s.radio.set_type(crate::vfo::types::DSC);
        s.radio.active_mut_freq(8_414_500);
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("DSC 6", c, r).unwrap();
        s.radio.set_type(crate::vfo::types::DSC);
        s.radio.active_mut_freq(6_312_000);
        s.radio.add_vfo("Voice", c, r).unwrap();
        s.radio.set_type(crate::vfo::types::VOICE);
        s.radio.focus_vfo(0);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.dsc_ui.vfo_meters = vec![(
            "DSC 6".into(),
            crate::vfo::types::DecoderMeter {
                level: 0.2,
                decoding: true,
            },
        )];
        let rows = crate::dsc_app::dsc_channels(&s);
        assert_eq!(
            rows.iter()
                .map(|c| (c.name.as_str(), c.active))
                .collect::<Vec<_>>(),
            vec![("Master", true), ("DSC 6", false)],
            "the Voice VFO has no row"
        );
        let screen = render_to_string(&s);
        assert!(screen.contains("8414.5 kHz"), "{screen}");
        assert!(screen.contains("6312.0 kHz"), "{screen}");
        assert!(screen.contains("DSC 6: No source"), "rows name their VFO");
        assert!(screen.contains("Master: No source"));
        assert!(!screen.contains("DECODING"), "stopped: idle");
        s.run = RunState::Running;
        assert!(render_to_string(&s).contains("DECODING"));
        // one DSC VFO: the row as before, no name
        s.radio.set_enabled(1, false);
        assert_eq!(crate::dsc_app::dsc_channels(&s).len(), 1);
        assert!(!render_to_string(&s).contains("Master: No source"));
    }

    #[test]
    fn the_dsc_view_shows_status_messages_detail_alert_and_function_keys() {
        use crate::dsc::enrich::samples;
        use crate::vfo::types::DataItem;
        let dir = std::env::temp_dir().join(format!("shellsdr-dscview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::with_mock_source();
        s.radio.set_type(crate::vfo::types::DSC);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        st.insert("desktop_notify".into(), false.into());
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(8_414_500);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.sync_dsc(1_792_497_600, false);
        let call = |sym: &[u8], age| DataItem::DscCall {
            symbols: sym.to_vec(),
            age_s: age,
        };
        s.dsc_receive(
            vec![call(&samples::SAFETY, 9.0), call(&samples::DISTRESS, 1.0)],
            1_792_497_610.0,
        );
        s.dsc_fkey(6);
        let screen = render_to_string(&s);
        assert!(screen.contains("Stopped"), "{screen}");
        assert!(screen.contains("msgs: 2"));
        assert!(screen.contains("8414.5 kHz"));
        assert!(screen.contains("Messages: 2 of 2"));
        assert!(screen.contains("TIME"));
        assert!(screen.contains("Message details"));
        assert!(screen.contains("DSC DISTRESS"), "banner and status bar");
        assert!(screen.contains("1Help"));
        assert!(screen.contains("9Menu"));
        s.dsc_fkey(9);
        let screen = render_to_string(&s);
        assert!(screen.contains("Detail layout"), "{screen}");
        s.dsc_ui.menu = Some((2, 0));
        let screen = render_to_string(&s);
        assert!(screen.contains("Online ship lookup"));
        assert!(screen.contains("Off"));
        s.dsc = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_drm_view_shows_the_receiver_services_and_texts() {
        use crate::vfo::types::{Availability, DRM, DataItem, registry};
        if registry()
            .iter()
            .find(|t| t.id() == DRM)
            .map(|t| t.availability())
            != Some(Availability::Ok)
        {
            eprintln!("libdbldrm.so.1 not found: skipped");
            return;
        }
        let mut s = AppState::with_mock_source();
        s.radio.set_type(DRM);
        s.radio.active_mut_freq(15_785_000);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.run = crate::app::RunState::Running;
        let info = crate::drm::DrmInfo {
            locked: true,
            snr_db: Some(17.0),
            mode: Some('B'),
            bandwidth_khz: Some(10.0),
            msc_qam: 16,
            services: vec![crate::drm::DrmService {
                index: 0,
                label: "KTWR  Japanese".into(),
                audio: true,
            }],
            label: "KTWR  Japanese".into(),
            codec: "AAC".into(),
            codec_supported: true,
            text: "Thank you for listening".into(),
            counts: [10, 10, 4, 4, 50, 49],
            ..Default::default()
        };
        s.drm_receive(vec![DataItem::DrmStatus(Box::new(info))], 1_795_600_689.0);
        let screen = render_to_string(&s);
        assert!(screen.contains("SNR 17.0 dB"), "{screen}");
        assert!(screen.contains("[1 KTWR  Japanese]"), "{screen}");
        assert!(screen.contains("Thank you for listening"), "{screen}");
        assert!(screen.contains("audio 49/50"), "{screen}");
    }

    #[test]
    fn the_hfdl_view_shows_status_channels_messages_detail_and_alert() {
        use crate::vfo::types::DataItem;
        let dir = std::env::temp_dir().join(format!("shellsdr-hfdlview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::with_mock_source();
        s.radio.set_type(crate::vfo::types::HFDL);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        st.insert("notifications".into(), false.into());
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(8_902_500);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.sync_hfdl(1_795_600_689, false);
        let frame = |text: &str, age| DataItem::HfdlFrame {
            freq_khz: 8942,
            m1: 1,
            octets: crate::hfdl::service::acars_frame(text, "H1"),
            age_s: age,
            level_db: -30.0,
            noise_db: -50.0,
            ferr_hz: 1.0,
        };
        s.hfdl_receive(
            vec![
                frame("REQPOS037B", 9.0),
                frame("ENG 1 FIRE LOOP B FAULT", 1.0),
            ],
            1_795_600_689.0,
        );
        s.hfdl_fkey(6);
        let screen = render_to_string(&s);
        assert!(screen.contains("msgs: 2"), "{screen}");
        assert!(screen.contains("8942"));
        assert!(screen.contains("Shannon"));
        assert!(screen.contains("Messages: 2 of 2"));
        assert!(screen.contains("ACARS H1"));
        assert!(screen.contains("Message details"));
        assert!(screen.contains("CAUTION"), "banner and detail");
        assert!(screen.contains("1Help"));
        assert!(screen.contains("4Watch"));
        s.hfdl_fkey(3);
        let screen = render_to_string(&s);
        assert!(screen.contains("RA7382"), "aircraft view\n{screen}");
        s.hfdl_fkey(3);
        let screen = render_to_string(&s);
        assert!(screen.contains("Krasnoyarsk"), "ground stations\n{screen}");
        s.hfdl_fkey(9);
        s.hfdl_ui.menu = Some((3, 0));
        let screen = render_to_string(&s);
        assert!(screen.contains("Emergency keywords"), "{screen}");
        s.hfdl = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_wsjt_view_shows_the_channels_the_decodes_and_the_clock() {
        use crate::vfo::types::DataItem;
        use crate::wsjt::worker::{Decode, Done};
        use crate::wsjt::{Dial, Status, Sub};
        let dir = std::env::temp_dir().join(format!("shellsdr-wsjtview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::with_mock_source();
        s.center_freq.retune(14_150_000);
        s.radio.set_type(crate::vfo::types::WSJT);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(14_100_000);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.location = Some((54.687, 25.28));
        s.sync_wsjt(1_800_000_000);
        let screen = render_to_string(&s);
        assert!(screen.contains("Waiting for the receiver"), "{screen}");
        let name = s.radio.active().name.clone();
        let ft8 = Dial::new(14_074_000.0, Sub::Ft8);
        let status = Status {
            channels: vec![(ft8, -60.0)],
            depth: vec![(Sub::Ft8, "Normal".into())],
            threads: 1,
            ..Default::default()
        };
        let decode = |text: &str, dt| Decode {
            text: text.into(),
            af_hz: 1234.0,
            snr_db: -7.0,
            dt_s: dt,
            drift_hz: None,
            wspr: None,
        };
        let done = Done {
            owner: 1,
            dial: ft8,
            period: 120_000_001,
            utc: Some(1_800_000_015),
            decodes: (0..5)
                .map(|i| {
                    decode(
                        if i == 0 {
                            "CQ DL1ABC JO62"
                        } else {
                            "OH2XYZ DL1ABC -12"
                        },
                        1.8,
                    )
                })
                .collect(),
            depth: "Normal".into(),
            ms: 300.0,
        };
        s.wsjt_receive(
            vec![
                DataItem::WsjtStatus(Box::new(status)),
                DataItem::WsjtDone(Box::new(done)),
            ],
            1_800_000_031.0,
        );
        let screen = render_to_string(&s);
        assert!(screen.contains("1 channel: FT8 14074"), "{screen}");
        assert!(screen.contains("CQ DL1ABC JO62"), "{screen}");
        assert!(screen.contains("km"), "the distance to JO62\n{screen}");
        assert!(screen.contains("Clock off by +1.8 s"), "{screen}");
        // the day file holds the five decodes
        let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        assert_eq!(files.len(), 1);
        let text = std::fs::read_to_string(files[0].path()).unwrap();
        assert_eq!(text.lines().count(), 5);
        assert!(text.contains(&format!("\"vfo\":\"{name}\"")), "{text}");
        assert!(
            screen.contains("[Decodes (5)]") && screen.contains("4Watch"),
            "{screen}"
        );
        // Stations: DL1ABC heard five times; F4 watches it, kept in the settings
        s.wsjt_fkey(3);
        let screen = render_to_string(&s);
        assert!(screen.contains("[Stations (1)]"), "{screen}");
        assert!(
            screen.contains("DL1ABC") && screen.contains("JO62"),
            "{screen}"
        );
        s.wsjt_fkey(4);
        assert_eq!(s.radio.active().type_settings()["watch"], "DL1ABC");
        let screen = render_to_string(&s);
        assert!(screen.contains("watched"), "{screen}");
        // the next call from DL1ABC rings the bell
        let again = Done {
            owner: 1,
            dial: ft8,
            period: 120_000_002,
            utc: Some(1_800_000_030),
            decodes: vec![decode("CQ DL1ABC JO62", 1.8)],
            depth: "Normal".into(),
            ms: 250.0,
        };
        s.wsjt_receive(vec![DataItem::WsjtDone(Box::new(again))], 1_800_000_046.0);
        assert!(s.wsjt_take_bell());
        // Balloons: none yet; F4 opens the list to follow
        assert!(s.wsjt_key(crate::ui::run::Action::Char('v')));
        let screen = render_to_string(&s);
        assert!(
            screen.contains("[Balloons (0)]") && screen.contains("4Balloons"),
            "{screen}"
        );
        s.wsjt_fkey(4);
        assert!(s.prompt.is_some());
        assert_eq!(
            s.wsjt_prompt_confirm(crate::app::PromptTarget::WsjtBalloons, "LY2BOS U4B"),
            Err("`LY2BOS U4B`: U4B needs its channel (0 to 599)".into())
        );
        assert_eq!(
            s.wsjt_prompt_confirm(crate::app::PromptTarget::WsjtBalloons, "ly2bos u4b 347"),
            Ok(())
        );
        s.prompt_cancel();
        assert_eq!(
            s.radio.active().type_settings()["balloons"],
            "LY2BOS U4B 347"
        );
        // Channels: the slots of FT8 14074
        assert!(s.wsjt_key(crate::ui::run::Action::Char('v')));
        let screen = render_to_string(&s);
        assert!(screen.contains("[Channels]"), "{screen}");
        assert!(
            screen.contains("FT8 14074") && screen.contains("FT8 6 decodes in 2 slots"),
            "{screen}"
        );
        // Regulars: today's calls counted from the day file
        s.wsjt_fkey(3);
        s.wsjt.as_mut().unwrap().regulars_mut().wait();
        assert!(s.wsjt_key(crate::ui::run::Action::Char('s')), "sort");
        let screen = render_to_string(&s);
        assert!(
            screen.contains("[Regulars]")
                && screen.contains("Regulars:")
                && screen.contains("DL1ABC"),
            "{screen}"
        );
        // back to the decodes: the CQ filter, then held by moving up
        s.wsjt_fkey(3);
        assert!(s.wsjt_key(crate::ui::run::Action::Char('c')));
        let screen = render_to_string(&s);
        assert!(
            screen.contains("[Decodes (2)]") && screen.contains("CQs only"),
            "{screen}"
        );
        s.wsjt_key(crate::ui::run::Action::Up);
        let screen = render_to_string(&s);
        assert!(
            screen.contains("held") && screen.contains("8Follow"),
            "{screen}"
        );
        s.wsjt = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_ale_view_picks_channels_and_shows_calls_stations_and_networks() {
        use crate::vfo::types::DataItem;
        let dir = std::env::temp_dir().join(format!("shellsdr-aleview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::with_mock_source();
        s.center_freq.retune(11_200_000);
        s.radio.set_type(crate::vfo::types::ALE);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        st.insert("notifications".into(), false.into());
        st.insert("watch".into(), "PLA".into());
        st.insert("span_khz".into(), 100.0.into());
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(11_200_000);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.location = Some((54.687, 25.28));
        s.sync_ale(1_796_728_753, false);
        // the HFGCS channel 11 226 is inside the span: written for the processor
        let chans = s.radio.active().type_settings()["channels"].clone();
        assert!(chans.as_str().unwrap().contains("11226.0"), "{chans}");
        assert!(!chans.as_str().unwrap().contains("9025.0"), "{chans}");
        // the VFO block: the channels after the span, the networks on
        let screen = render_to_string(&s);
        assert!(screen.contains("Span: 100 kHz (1 channel)"), "{screen}");
        assert!(screen.contains("Networks: [HFGCS]"), "{screen}");
        assert!(!screen.contains("Soundings:"));
        s.nav.focus = crate::ui::nav::Focus::Radio;
        s.activate_recorder_field(RadioField::Networks);
        assert_eq!(s.nav.focus, crate::ui::nav::Focus::WorkArea);
        assert_eq!(
            s.ale.as_ref().unwrap().tab,
            crate::ale::service::Tab::Networks
        );
        s.ale.as_mut().unwrap().tab = crate::ale::service::Tab::Calls;
        let call = crate::ale::rx::RxCall {
            channel: crate::ale::rx::Channel {
                khz: 11226.0,
                lsb: false,
            },
            age_s: 8.0,
            call: crate::ale::call::Call {
                kind: crate::ale::call::Kind::Sound,
                start: 0,
                end: 8 * 8000,
                from: "PLA".into(),
                twas: true,
                to: vec![],
                amd: vec![],
                dtm: None,
                lqa: None,
                cmds: vec![],
                words: vec!["TWAS PLA".into()],
                received: 20,
                corrected: 0,
                lost: 0,
                snr_db: 21.0,
            },
        };
        s.ale_receive(vec![DataItem::AleCall(Box::new(call))], 1_796_728_761.0);
        assert!(s.ale_take_bell(), "PLA is watched");
        s.ale_fkey(6);
        let screen = render_to_string(&s);
        assert!(screen.contains("calls: 1"), "{screen}");
        assert!(screen.contains("11 226.0"), "the channels box\n{screen}");
        assert!(screen.contains("WATCH"), "the banner\n{screen}");
        assert!(screen.contains("Call details"), "{screen}");
        assert!(screen.contains("HFGCS Lajes"), "{screen}");
        assert!(screen.contains("1Help") && screen.contains("4Watch"));
        s.ale_fkey(3);
        let screen = render_to_string(&s);
        assert!(screen.contains("Stations: 1"), "{screen}");
        assert!(screen.contains("Lajes"), "{screen}");
        s.ale_fkey(3);
        let screen = render_to_string(&s);
        assert!(screen.contains("[x] HFGCS"), "networks\n{screen}");
        // switching HFGCS off takes its channel away
        s.ale_key(crate::ui::run::Action::Enter);
        s.sync_ale(1_796_728_762, false);
        let chans = s.radio.active().type_settings()["channels"].clone();
        assert!(!chans.as_str().unwrap().contains("11226.0"), "{chans}");
        s.ale_fkey(3);
        let screen = render_to_string(&s);
        assert!(screen.contains("Channels ("), "{screen}");
        s.ale_fkey(9);
        s.ale_ui.menu = Some((3, 0));
        let screen = render_to_string(&s);
        assert!(screen.contains("Update the lists"), "{screen}");
        s.ale = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_navtex_view_shows_live_text_messages_detail_and_alert() {
        use crate::vfo::types::DataItem;
        let dir = std::env::temp_dir().join(format!("shellsdr-navtexview-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::with_mock_source();
        s.radio.set_type(crate::vfo::types::NAVTEX);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        st.insert("notifications".into(), false.into());
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(518_000);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.location = Some((54.687, 25.28));
        s.sync_navtex(1_795_600_689, false);
        let text = |t: &str| DataItem::NavtexText {
            text: t.into(),
            age_s: 0.0,
            afc_hz: 3.0,
            sync: true,
        };
        s.navtex_receive(
            vec![
                text("ZCZC UA12\nTALLINN NAV WARNING 12\nWRECK IN POSITION\nNNNN\n"),
                text("ZCZC UD13\nMAN OVERBOARD\nNNNN\n"),
                text("ZCZC UE14\nGALE"),
            ],
            1_795_600_689.0,
        );
        s.navtex_fkey(6);
        let screen = render_to_string(&s);
        assert!(screen.contains("AFC +3 Hz"), "{screen}");
        assert!(screen.contains("receiving ZCZC UE14"), "{screen}");
        assert!(screen.contains("Messages: 2 of 2"), "{screen}");
        assert!(screen.contains("Tallinn"), "{screen}");
        assert!(screen.contains("Search and rescue"), "{screen}");
        assert!(
            screen.contains("MAN OVERBOARD"),
            "detail and banner\n{screen}"
        );
        assert!(screen.contains("[a: acknowledge]"), "{screen}");
        assert!(screen.contains("3Live"), "{screen}");
        s.navtex_fkey(9);
        s.navtex_ui.menu = Some((2, 0));
        let screen = render_to_string(&s);
        assert!(screen.contains("Add NAVTEX bookmarks"), "{screen}");
        s.navtex = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn two_navtex_vfos_each_show_their_own_live_text_and_state() {
        use crate::vfo::types::DataItem;
        let dir = std::env::temp_dir().join(format!("shellsdr-twovfos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = AppState::with_mock_source();
        s.center_freq.retune(500_000);
        s.radio.set_type(crate::vfo::types::NAVTEX);
        let mut st = s.radio.active().type_settings();
        st.insert(
            "message_dir".into(),
            dir.to_string_lossy().into_owned().into(),
        );
        st.insert("notifications".into(), false.into());
        s.radio.set_active_type_settings(&st);
        s.radio.active_mut_freq(518_000);
        let (c, r) = (s.center_hz(), s.display_span_hz());
        s.radio.add_vfo("Local", c, r).unwrap();
        s.with_vfo(1, |s| {
            s.radio.set_type(crate::vfo::types::NAVTEX);
            s.radio.set_active_type_settings(&st);
            s.radio.active_mut_freq(490_000);
        });
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.sync_navtex(1_795_600_689, false);
        let text = |t: &str, afc: f32| DataItem::NavtexText {
            text: t.into(),
            age_s: 0.0,
            afc_hz: afc,
            sync: true,
        };
        s.receive_vfo_data(
            Some("Master"),
            vec![text("TALLINN WEATHER", 3.0)],
            1_795_600_689.0,
        );
        s.receive_vfo_data(
            Some("Local"),
            vec![text("LOCAL NEWS", -7.0)],
            1_795_600_690.0,
        );
        s.focus_vfo(0);
        let screen = render_to_string(&s);
        assert!(screen.contains("Live: Master 518.0 kHz"), "{screen}");
        assert!(screen.contains("TALLINN WEATHER"), "{screen}");
        assert!(!screen.contains("LOCAL NEWS"), "{screen}");
        assert!(screen.contains("AFC +3 Hz"), "{screen}");
        s.focus_vfo(1);
        let screen = render_to_string(&s);
        assert!(screen.contains("Live: Local 490.0 kHz"), "{screen}");
        assert!(screen.contains("LOCAL NEWS"), "{screen}");
        assert!(!screen.contains("TALLINN WEATHER"), "{screen}");
        assert!(screen.contains("AFC -7 Hz"), "{screen}");
        s.navtex = None;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_fax_view_shows_its_keys_when_the_library_is_there() {
        let mut s = AppState::with_mock_source();
        s.radio.set_type(crate::vfo::types::FAX);
        s.radio.active_mut_freq(3_855_000);
        s.select_work_tab(crate::config::WorkAreaTab::Vfo);
        s.vfo_view_visible = true;
        s.sync_fax(1_792_497_600);
        let screen = render_to_string(&s);
        match crate::fax::ffi::shared() {
            Ok(_) => {
                assert!(screen.contains("1Help"), "{screen}");
                assert!(screen.contains("2Save"));
                assert!(screen.contains("6Auto"));
                assert!(screen.contains("9Menu"));
                assert!(screen.contains("Start the receiver"));
                assert!(s.nav.work_area, "the view joins the TAB order");
                s.fax_fkey(9);
                let screen = render_to_string(&s);
                assert!(screen.contains("Save the picture"), "{screen}");
            }
            // without libfax.so.1 the type cannot be chosen
            Err(_) => assert_eq!(s.radio.active().vfo_type, crate::vfo::types::VOICE),
        }
    }

    #[test]
    fn a_dsc_vfo_shows_its_folder_and_the_always_on_native_row() {
        let mut s = AppState::with_mock_source();
        s.radio.set_type(crate::vfo::types::DSC);
        let screen = render_scrolled(&mut s, 120, 70);
        assert!(screen.contains("Type: DSC"), "{screen}");
        assert!(screen.contains("Messages: (default)"));
        assert!(screen.contains("Rec: [x] Native (dsc, always)"));
        assert!(!screen.contains("Mute VFO"), "no audio");
    }

    #[test]
    fn record_button_shows_idle_waiting_running_and_error_states() {
        let mut s = AppState::with_mock_source();
        let screen = render_scrolled(&mut s, 120, 70);
        assert!(screen.contains("Rec: [x] Native (audio)"));
        assert!(screen.contains("[ ] Baseband"));
        assert!(screen.contains("[ ] Minimize baseband"));
        assert!(screen.contains("Name: $t_$f_$h-$m-$s_$d-$M-$y"));
        assert!(screen.contains("[Record]"));
        s.toggle_recording();
        let screen = render_scrolled(&mut s, 120, 70);
        assert!(
            screen.contains("[Stop] waits for Start"),
            "armed while stopped"
        );
        s.run = RunState::Running;
        s.rec_view = Some(crate::app::RecView {
            file: "a.wav".into(),
            seconds: 3723.0,
            bytes: 12_340_000,
            dropped: 0,
        });
        let screen = render_scrolled(&mut s, 120, 70);
        assert!(screen.contains("[Stop] REC 01:02:03 12.3 MB"), "{screen}");
        s.radio.stop_recording();
        s.rec_error = Some("Permission denied".into());
        let screen = render_scrolled(&mut s, 120, 70);
        assert!(screen.contains("[Record] Permission"), "error shown");
    }

    #[test]
    fn status_bar_shows_dsp_load_and_overflows_while_running() {
        let mut s = AppState::with_mock_source();
        s.dsp_load = 0.123;
        assert!(!render_to_string(&s).contains("DSP"), "hidden when stopped");
        s.run = RunState::Running;
        let screen = render_to_string(&s);
        assert!(screen.contains("DSP 12%"));
        assert!(!screen.contains("OVF"), "no overflow mark when none");
        s.dsp_overflows = 3;
        assert!(render_to_string(&s).contains("OVF 3"));
    }

    #[test]
    fn strip_title_shows_utc_and_local_time() {
        let mut s = AppState::with_mock_source();
        s.utc = crate::bookmarks::model::UtcNow {
            hhmm: 1835,
            weekday: 3,
        };
        assert!(render_to_string(&s).contains("Bookmarks  UTC 18:35"));
        assert!(
            !render_to_string(&s).contains("Local"),
            "omitted when unknown"
        );
        s.local_hhmm = Some(2035);
        assert!(render_to_string(&s).contains("Bookmarks  UTC 18:35, Local: 20:35"));
    }

    #[test]
    fn long_folder_keeps_its_end_visible() {
        assert_eq!(
            fit_start("/home/user/ShellSDR/recordings", 12),
            "…/recordings"
        );
        assert_eq!(fit_end("abcdef", 4), "abc…");
        assert_eq!(fit_end("abc", 4), "abc");
    }

    #[test]
    fn file_source_view_without_a_file_asks_for_one() {
        let mut s = AppState::with_mock_source();
        s.toggle_source_kind();
        let screen = render_to_string(&s);
        assert!(screen.contains("Kind: SoapySDR [File]"));
        assert!(screen.contains("File: (choose)"));
        assert!(screen.contains("ENTER on File: open a WAV"));
        assert!(!screen.contains("[Rewind]"), "no transport without a file");
    }

    #[test]
    fn file_source_view_shows_info_position_and_transport() {
        let mut s = AppState::with_mock_source();
        s.toggle_source_kind();
        s.source.file.path = Some("/x/20261104T100029_baseband_13264000Hz.wav".into());
        s.source.file.meta = Some(crate::source::file::FileMeta {
            sample_rate: 250_000,
            frames: 250_000 * 40 + 50_000,
            center_hz: Some(13_264_000),
            format: crate::source::file::SampleFormat::I16,
            tuning: None,
        });
        s.source.file.position = 250_000 * 12 + 100_000;
        s.left_panel_width = 40;
        let screen = render_to_string(&s);
        assert!(screen.contains("250 kHz  13.264000 MHz"), "{screen}");
        assert!(screen.contains("0:12.4 / 0:40.2"), "position / duration");
        assert!(screen.contains("[Start] [Max] [Rewind]"));
        assert!(screen.contains("Back: [5s] [10s] [30s] [1m] [5m]"));
        assert!(screen.contains("Fwd:  [5s] [10s] [30s] [1m] [5m]"));
        assert!(
            screen.contains("baseband_13264000Hz.wav"),
            "status bar names the file"
        );
        s.left_panel_width = crate::ui::layout::LEFT_PANEL_MIN_WIDTH;
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Back: [5s][10s][30s][1m][5m]"),
            "packed in a narrow panel: {screen}"
        );
        s.left_panel_width = 40;
        s.run = RunState::Running;
        assert!(render_to_string(&s).contains("[Stop] [Max] [Rewind]"));
        s.source.file.fast = true;
        s.source.file.speed = Some(23.4);
        let screen = render_to_string(&s);
        assert!(screen.contains("[Stop] [1×] [Rewind]"), "{screen}");
        assert!(screen.contains("▶▶23×"), "the speed reached");
    }

    #[test]
    fn file_buttons_are_clickable_targets() {
        use crate::source::model::FileButton;
        let mut s = AppState::with_mock_source();
        s.toggle_source_kind();
        s.source.file.meta = Some(crate::source::file::FileMeta {
            sample_rate: 1000,
            frames: 100_000,
            center_hz: None,
            format: crate::source::file::SampleFormat::I16,
            tuning: None,
        });
        let backend = TestBackend::new(120, 50);
        let mut terminal = Terminal::new(backend).unwrap();
        let mut hits = crate::ui::mouse::HitMap::default();
        terminal.draw(|f| hits = render_with_hits(f, &s)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let find = |text: &str| -> (u16, u16) {
            for y in 0..buf.area.height {
                let row: String = (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect();
                if let Some(i) = row.find(text) {
                    let x = row[..i].chars().count() as u16;
                    return (x + 1, y);
                }
            }
            panic!("{text} not on screen");
        };
        let (x, y) = find("[Rewind]");
        assert_eq!(
            hits.hit(x, y),
            Some(HitTarget::FileButton(FileButton::Rewind))
        );
        let (x, y) = find("[1m]");
        assert_eq!(
            hits.hit(x, y),
            Some(HitTarget::FileButton(FileButton::Back(3))),
            "the first [1m] is on the Back row"
        );
    }

    #[test]
    fn radio_audio_line_shows_selected_device() {
        let mut s = AppState::with_mock_source();
        s.radio
            .set_audio_options(vec![crate::engine::audio::OutputOption {
                label: "USB Out".into(),
                target: crate::engine::audio_target::AudioTarget::CpalDevice("USB Out".into()),
            }]);
        s.radio.set_active_audio(Some("USB Out".to_string()));
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Audio: USB Out"),
            "radio view shows the selected audio device"
        );
    }

    #[test]
    fn radio_audio_line_shows_pipewire_sink_without_prefix() {
        let mut s = AppState::with_mock_source();
        s.radio.set_active_audio(Some("pw:VirtualSink".to_string()));
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Audio: VirtualSink"),
            "PipeWire sink shown by node name, not the pw: prefix"
        );
    }

    #[test]
    fn the_spectrum_draws_a_dotted_line_at_each_strip_bookmark() {
        use crate::bookmarks::model::{Bookmark, BookmarkList, BookmarkStore};
        let mut s = AppState::with_mock_source();
        s.spectrum = vec![-120.0; 1024];
        let c = s.center_hz();
        let mut list = BookmarkList::new("L");
        list.bookmarks = vec![Bookmark {
            name: "Up".into(),
            frequency_hz: c + (s.display_span_hz() / 4.0) as u64,
            ..Bookmark::default()
        }];
        s.bookmarks = crate::bookmarks::manager::BookmarkManager::new(BookmarkStore {
            lists: vec![list],
            ..BookmarkStore::default()
        });
        let screen = render_to_string(&s);
        let rows: Vec<&str> = screen.lines().collect();
        let dotted = rows.iter().filter(|r| r.contains('┊')).count();
        assert!(dotted >= 3, "a line down the plot: {screen}");
        // A window draws its own plot over the cells: the line goes with it.
        let marks = |s: &mut AppState| -> Vec<f64> {
            crate::ui::screen::prepare(s, ratatui::layout::Rect::new(0, 0, 160, 50));
            let (_, hits) = crate::ui::screen::render_offscreen(s, 160, 50);
            hits.overlays
                .iter()
                .find_map(|o| match o {
                    crate::remote::wire::Overlay::Spectrum { bookmarks, .. } => {
                        Some(bookmarks.clone())
                    }
                    _ => None,
                })
                .expect("a spectrum overlay")
        };
        assert_eq!(
            marks(&mut s),
            vec![(c + (s.display_span_hz() / 4.0) as u64) as f64]
        );
        // Hidden from the strip: no line.
        s.bookmarks.toggle_visibility();
        assert!(!render_to_string(&s).contains('┊'));
        assert!(marks(&mut s).is_empty());
    }

    #[test]
    fn radio_module_shows_master_vfo_controls() {
        let s = AppState::with_mock_source();
        let screen = render_to_string(&s);
        assert!(screen.contains("Master"), "Master VFO name visible");
        assert!(
            screen.contains("(•) NFM ( ) WFM ( ) AM"),
            "the modes as radio buttons, NFM picked"
        );
        assert!(screen.contains("Bandwidth"), "bandwidth visible");
        assert!(screen.contains("Step: [◂ 2.5 kHz ▸]"), "step visible");
        assert!(screen.contains("Audio"), "audio device line visible");
        assert!(screen.contains("Hz"), "frequency displayed");
    }

    #[test]
    fn cw_mode_shows_tone_control() {
        let mut s = AppState::with_mock_source();
        // Cycle to CW.
        s.radio.set_mode(crate::vfo::model::Mode::Cw);
        let screen = render_to_string(&s);
        assert!(
            screen.contains("CW tone"),
            "CW tone control visible in CW mode"
        );
    }

    #[test]
    fn global_bar_shows_theme_label() {
        let s = AppState::default();
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Theme:"),
            "theme control visible in global bar"
        );
        assert!(screen.contains("Default"), "default theme labelled");
    }

    #[test]
    fn theme_cycles_to_retro() {
        let mut s = AppState::default();
        s.cycle_theme();
        let screen = render_to_string(&s);
        assert!(screen.contains("Retro"), "retro theme labelled after cycle");
    }

    #[test]
    fn editing_frequency_marks_the_field() {
        use crate::ui::nav::Focus;
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Radio;
        // Enter edit on the frequency field.
        s.radio.toggle_edit(0, 2_000_000_000);
        assert!(s.radio.is_editing());
        // Render should not panic and still shows the frequency.
        let screen = render_to_string(&s);
        assert!(
            screen.contains("Freq:"),
            "frequency field rendered while editing"
        );
    }

    /// Render at a given size with scroll reconciled (as the event loop does).
    fn render_scrolled(state: &mut AppState, w: u16, h: u16) -> String {
        let full = ratatui::layout::Rect::new(0, 0, w, h);
        let regions = crate::ui::layout::compute_layout(
            full,
            state.strip_rows_shown(),
            state.left_panel_width,
        );
        state.reconcile_left_scroll(regions.left_panel.height);
        let backend = TestBackend::new(w, h);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, state)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut out = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                out.push_str(buffer[(x, y)].symbol());
            }
            out.push('\n');
        }
        out
    }

    #[test]
    fn small_terminal_keeps_focused_field_visible_not_clipped() {
        // A short terminal where the Radio module can't fully fit. Focus the
        // last field ([Record]) and confirm it is visible (scrolled into
        // view), which it would not be if content clipped behind the frame.
        use crate::ui::nav::Focus;
        let mut s = AppState::with_mock_source();
        s.nav.focus = Focus::Radio;
        // Move to the last visible field ([Add VFO]).
        let n = s.radio.visible_fields().len();
        for _ in 0..(n - 1) {
            s.radio.field_next();
        }
        assert_eq!(s.radio.field(), crate::vfo::radio::RadioField::AddVfo);
        let screen = render_scrolled(&mut s, 80, 14);
        assert!(
            screen.contains("[Add VFO]"),
            "focused last field scrolled into view on a short terminal"
        );
    }

    #[test]
    fn overflowing_panel_shows_a_scrollbar() {
        // Force overflow by using a very short terminal; a scrollbar thumb or
        // arrow should appear in the left panel column.
        let mut s = AppState::with_mock_source();
        let screen = render_scrolled(&mut s, 80, 12);
        let has_sb = screen.contains('▲') || screen.contains('▼') || screen.contains('█');
        assert!(has_sb, "scrollbar indicator present when content overflows");
    }

    /// Return the foreground color of the first cell whose symbol matches the
    /// first char of `needle`, searching row by row. Used to assert theming
    /// reaches non-VFO regions.
    fn fg_of_text(state: &AppState, needle: &str) -> Option<ratatui::style::Color> {
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, state)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let first = needle.chars().next().unwrap().to_string();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                if buffer[(x, y)].symbol() == first {
                    return buffer[(x, y)].style().fg;
                }
            }
        }
        None
    }

    #[test]
    fn retro_theme_colors_non_vfo_text_green() {
        use ratatui::style::Color;
        // The status bar text ("ShellSDR...") should be the retro mid-green,
        // not the default gray, proving theming reaches outside the VFO.
        let mut s = AppState::default();
        s.cycle_theme(); // Retro
        let fg = fg_of_text(&s, "ShellSDR");
        assert!(
            matches!(fg, Some(Color::Rgb(_, g, _)) if g > 0x50),
            "status bar text uses retro green, got {fg:?}"
        );
    }

    #[test]
    fn bookmarks_module_shows_controls_rows_and_details() {
        use crate::bookmarks::model::{Bookmark, BookmarkList, BookmarkStore, UtcNow};
        let mut list = BookmarkList::new("VOLMET");
        list.bookmarks = vec![Bookmark {
            name: "Rostov".into(),
            frequency_hz: 8_939_000,
            start_utc: 100,
            end_utc: 200,
            settings: crate::bookmarks::model::voice_part(
                crate::vfo::model::Mode::Usb,
                Some(2_300.0),
                None,
            ),
            ..Bookmark::default()
        }];
        let mut s = AppState::with_mock_source();
        s.bookmarks = crate::bookmarks::manager::BookmarkManager::new(BookmarkStore {
            lists: vec![list],
            ..BookmarkStore::default()
        });
        s.nav.collapsed.source = true;
        s.utc = UtcNow {
            hhmm: 1200,
            weekday: 0,
        };
        let screen = render_to_string(&s);
        for needle in [
            "[Manager] [Quick Add]",
            "List: VOLMET",
            "Find(/):",
            "8939 Rostov",
            "USB 2.3 kHz  0100-0200",
            "UTC 12:00",
        ] {
            assert!(screen.contains(needle), "{needle:?} visible");
        }
        // Off air at 12:00: the row is dim.
        let theme = s.theme();
        assert_eq!(fg_at_needle(&s, "8939 Rostov"), Some(theme.dim));
    }

    #[test]
    fn strip_tick_sits_on_the_vfo_marker_column() {
        use crate::bookmarks::model::{Bookmark, BookmarkList, BookmarkStore};
        let mut list = BookmarkList::new("FM");
        list.bookmarks = vec![Bookmark {
            name: "Radiocentras".into(),
            frequency_hz: 100_437_000,
            ..Bookmark::default()
        }];
        let mut s = AppState::with_mock_source();
        s.bookmarks = crate::bookmarks::manager::BookmarkManager::new(BookmarkStore {
            lists: vec![list],
            ..BookmarkStore::default()
        });
        s.radio.active_mut_freq(100_437_000);
        s.spectrum = vec![-70.0; 4096];
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &s)).unwrap();
        let buf = terminal.backend().buffer().clone();
        let col_of = |sym: &str| {
            (0..buf.area.height)
                .flat_map(|y| (0..buf.area.width).map(move |x| (x, y)))
                .find(|&(x, y)| buf[(x, y)].symbol() == sym)
                .map(|(x, _)| x)
        };
        let tick = col_of("┬").expect("strip tick drawn");
        let marker = col_of("┃").expect("VFO marker drawn");
        assert_eq!(tick, marker, "bookmark tick aligned with the VFO marker");
    }

    #[test]
    fn retro_theme_colors_borders_green() {
        use ratatui::style::Color;
        // A border cell should be retro green under the retro theme. Border
        // glyphs are box-drawing chars; find one and check its fg.
        let mut s = AppState::default();
        s.cycle_theme();
        let backend = TestBackend::new(120, 40);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &s)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        let mut found_green_border = false;
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                let sym = buffer[(x, y)].symbol();
                if (sym == "─" || sym == "│")
                    && let Some(Color::Rgb(_, g, _)) = buffer[(x, y)].style().fg
                    && g > 0x50
                {
                    found_green_border = true;
                }
            }
        }
        assert!(found_green_border, "at least one border is retro green");
    }

    #[test]
    fn global_bar_shows_mute_after_volume_and_a_help_button() {
        let mut s = AppState::default();
        let screen = render_to_string(&s);
        let vol = screen.find("Vol[").unwrap();
        let mute = screen.find("[ ] Mute").expect("unmuted checkbox");
        let spec = screen.find("[Spectrum:").unwrap();
        assert!(vol < mute && mute < spec, "Vol, then Mute, then Spectrum");
        assert!(screen.contains("[?] Help"));
        s.muted = true;
        assert!(render_to_string(&s).contains("[x] Mute"));
    }

    #[test]
    fn help_popup_lists_key_bindings() {
        let mut s = AppState::default();
        s.toggle_help();
        let screen = render_to_string(&s);
        assert!(screen.contains("Help: keys"));
        assert!(screen.contains("Spectrum on / off"));
        assert!(screen.contains("Waterfall on / off"));
        assert!(screen.contains("Mute / unmute the audio"));
    }

    #[test]
    fn the_ale_networks_fit_with_the_count_of_the_rest() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(networks_text(&[], 20), "[none]");
        let four = n(&["HFGCS", "HFLink", "ICRC", "FEMA"]);
        assert_eq!(networks_text(&four, 40), "[HFGCS,HFLink,ICRC,FEMA]");
        assert_eq!(networks_text(&four, 18), "[HFGCS,HFLink,+2]");
        assert_eq!(networks_text(&four, 3), "[HFGCS,+3]", "at least one name");
    }

    #[test]
    fn radio_module_shows_the_type_and_schema_rows() {
        let mut s = AppState::with_mock_source();
        s.radio.set_mode(crate::vfo::model::Mode::Cw);
        let screen = render_to_string(&s);
        for t in [
            "Type: Voice",
            "( ) DSB ( ) USB ( ) LSB",
            "(•) CW",
            "Bandwidth: 200 Hz",
            "Step: [◂ 10 Hz ▸]",
            "CW tone: 800 Hz",
        ] {
            assert!(screen.contains(t), "{t} drawn");
        }
    }
}
