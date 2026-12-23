//! Help popup: every key binding, grouped by section (pure model + render).
//!
//! Opened with `?` or the Global bar's `[?] Help` button. It is modal: the
//! arrows, PgUp/PgDn, Home/End and the wheel scroll it; Esc, ENTER, `?` or a
//! click outside close it. The content is static text kept next to the key
//! translation (`ui::run::translate_key`): when a binding changes, update the
//! table here (a test checks that every global accelerator is listed).

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Widget};

use crate::ui::theme::Theme;

/// One help section: a heading and its (keys, description) rows.
pub struct HelpSection {
    pub title: &'static str,
    pub rows: &'static [(&'static str, &'static str)],
}

/// The help content, in display order.
pub const SECTIONS: &[HelpSection] = &[
    HelpSection {
        title: "Global",
        rows: &[
            ("?", "Show / hide this help"),
            ("q", "Quit (stop the source first)"),
            ("Space", "Start / stop the source (asks to stop)"),
            ("m", "Mute / unmute the audio"),
            ("[", "Spectrum on / off"),
            ("]", "Waterfall on / off"),
            ("c", "Center / Pan / Free (clicks, the wheel)"),
            ("t", "Next theme"),
            ("T", "Next waterfall colors"),
            ("w", "Work Area: Spectrum / VFO tab"),
            ("l", "Work Area: Tabs / Split layout"),
            ("o", "Open the module's page or VFO's view"),
            ("v / V", "Next / previous VFO becomes active"),
            ("Ctrl+Shift+←/→", "Left panel narrower / wider"),
            ("A", "Arrange the left-panel modules"),
            ("Alt+↑/↓", "Move the focused module up / down"),
            ("/", "Find a bookmark (focuses Bookmarks)"),
            ("Letters", "A focused view's own letters come first"),
        ],
    },
    HelpSection {
        title: "Arranging modules (A, [Arrange])",
        rows: &[
            ("Tab / Shift+Tab", "Next / previous module"),
            ("Ctrl+1…7", "Pick module 1…7"),
            ("Up / Down", "Move the module up / down"),
            ("▲ / ▼", "The same with the mouse"),
            ("R", "The built-in order"),
            ("Enter", "Keep the order ([Done])"),
            ("Esc", "Back to the order before"),
        ],
    },
    HelpSection {
        title: "Navigation",
        rows: &[
            ("Tab / Shift+Tab", "Next / previous region"),
            ("Ctrl+1…9", "Go to module / VFO 1…9 from the top"),
            ("Hold Ctrl", "Their numbers in the titles ([5])"),
            ("Alt+1…9", "The same as Ctrl (any terminal)"),
            ("Up / Down", "Previous / next control in the region"),
            ("Left / Right", "Change the selected control"),
            ("Enter", "Activate: toggle, open a list, edit"),
            ("Esc", "Cancel the edit / close the list"),
            ("Esc in a page", "Give the Work Area back to the VFO"),
            ("+ / -", "Expand / collapse the focused module"),
            ("Del", "On a VFO's [Remove]: remove the VFO"),
            ("PgUp / PgDn", "Scroll the left panel"),
        ],
    },
    HelpSection {
        title: "Frequency editing",
        rows: &[
            ("Enter", "Start / stop editing"),
            ("Left / Right", "Select a digit"),
            ("Up / Down", "Increase / decrease the digit"),
            ("0-9", "Type a digit"),
            ("z", "Zero the digits right of the cursor"),
            ("(each change)", "Tunes at once, as SDR++"),
            ("Esc", "Stop editing"),
            ("[Center]", "The VFO follows the center"),
        ],
    },
    HelpSection {
        title: "Source: baseband file",
        rows: &[
            ("Enter on Kind", "SoapySDR / File / Network"),
            ("Enter on File", "Open the file dialog"),
            ("Left / Right", "Select a transport / skip button"),
            ("Enter", "Press it (Start/Stop, Max, Rewind, skip)"),
            ("[Max] / [1×]", "As fast as decoding allows / real time"),
        ],
    },
    HelpSection {
        title: "Source: network",
        rows: &[
            ("Enter on Server", "host:port of a shellsdr --serve"),
            ("Enter on Token", "The server's --token"),
            ("← / → on Audio", "Opus bit rate or PCM"),
            ("Enter on Device", "Choose the server's input"),
            ("Space", "Start / stop it on the server"),
            ("[Open window]", "A sharing ShellSDR's screen here"),
        ],
    },
    HelpSection {
        title: "Sharing and windows",
        rows: &[
            ("Enter on Share", "Share this screen: On / Off"),
            ("Enter on Listen", "Address (0.0.0.0: every interface)"),
            ("Enter on Token", "The secret a viewer must give"),
            ("[Disconnect]", "Close the viewer's window"),
            ("F12 / Ctrl+]", "In a window: back to this ShellSDR"),
            ("Alt+M", "In a window: mute it here"),
            ("Alt+C", "In a window: its compression"),
            ("Ctrl+Up / Down", "In a window: its volume here"),
        ],
    },
    HelpSection {
        title: "File dialog",
        rows: &[
            ("Up / Down", "Move in the list"),
            ("PgUp / PgDn", "Page through the list"),
            ("Enter / →", "Open the folder / choose the file"),
            ("← / Backspace", "Parent folder ([Up])"),
            ("a-z", "Jump to the next name starting with it"),
            ("~", "Home folder ([Home])"),
            ("Tab", "List / buttons ([Path…] types a path)"),
            ("F3", "In a folder prompt: browse ([Select])"),
            ("Esc", "Close ([Cancel])"),
        ],
    },
    HelpSection {
        title: "Spectrum / Waterfall",
        rows: &[
            ("a", "dB range: auto / manual"),
            (", / .", "dB ceiling down / up"),
            ("< / >", "dB floor down / up"),
        ],
    },
    HelpSection {
        title: "Bookmarks list",
        rows: &[
            ("Up / Down", "Move (past the ends: Find / [Manager])"),
            ("Left / Right", "Previous / next bookmark list"),
            ("Home / End", "First / last bookmark"),
            ("PgUp / PgDn", "Page through the bookmarks"),
            ("Enter", "Tune the selected bookmark"),
            ("/", "Type a filter (Enter keeps, Esc clears)"),
            ("[Quick Add]", "The VFO into the list, no editor"),
        ],
    },
    HelpSection {
        title: "Bookmarks page ([Manager], o)",
        rows: &[
            ("Up / Down", "Lists, buttons, settings, table"),
            ("Left / Right", "Buttons, steppers; list on the rows"),
            ("Enter", "Press / open the list / tune"),
            ("F2 / F3", "Add (from the VFO) / edit, in the page"),
            ("F4 / F5", "Copy / move to another list"),
            ("F6 / F7", "Tune / find"),
            ("F8 / Delete", "Remove the bookmark (asks first)"),
            ("F9", "Menu: tune on another VFO, in a new VFO"),
            ("Shift+F6", "Tune in a new VFO"),
            ("Esc", "Back to the VFO view"),
        ],
    },
    HelpSection {
        title: "Schedule",
        rows: &[
            ("Up / Down", "Move between controls and jobs"),
            ("Home / End", "First / last job"),
            ("Enter", "Switch / open the job on the page"),
            ("Enter, ▶ / ▼", "Fold / unfold a group"),
            ("Scheduler: [On]", "Also resumes the current job"),
            ("F9", "Run Now: the selected job / group"),
        ],
    },
    HelpSection {
        title: "Stations (EiBi schedule)",
        rows: &[
            ("[x] in the title", "Module on / off (off frees it)"),
            ("[x] Lookup", "List follows the VFO frequency"),
            ("[ ] On strip", "Stations on air on the strip"),
            ("Don't navigate", "Clicks, Enter only select (F6 tunes)"),
            ("Up / Down", "Buttons, checkboxes, Find, the list"),
            ("Enter / F6", "Tune the selected station"),
            ("F4", "Copy it to bookmarks (editor opens)"),
            ("/", "Find by the station's name"),
            ("[Update]", "Download this season from EiBi"),
        ],
    },
    HelpSection {
        title: "Stations page ([Manager], o)",
        rows: &[
            ("↑ ↓ PgUp PgDn", "Move in the table"),
            ("Enter / F6", "Tune"),
            ("F3 / F4 / F5", "Schedule file / copy / update"),
            ("F7, /", "Filters: name, language, time, kHz"),
            ("F2", "±5 kHz around the frequency"),
            ("TAB (typing)", "Next filter; Esc clears it"),
            ("F8 / F9", "On air now / UTC or local time"),
            ("On strip", "Stations on air on the strip"),
            ("Esc", "Back to the VFO view"),
        ],
    },
    HelpSection {
        title: "Report page ([Report], o)",
        rows: &[
            ("F3", "Today, Month, Lifetime, Log, Settings"),
            ("F4 / F5, ← / →", "Older / newer day or month"),
            ("↑ ↓ PgUp PgDn", "Scroll"),
            ("F6", "Log: all, warnings, errors, a category"),
            ("F7", "Local time / UTC"),
            ("Settings", "Status page: for phones"),
            ("Esc", "Back to the VFO view"),
        ],
    },
    HelpSection {
        title: "Schedule page ([Manager], o)",
        rows: &[
            ("Up / Down", "Switches, lists, list buttons, jobs"),
            ("Left / Right", "Switches, buttons; list elsewhere"),
            ("Enter", "Flip / press / edit the job"),
            ("[Activate]", "Only the active list (●) runs"),
            ("F6", "Move the job or group to another list"),
            ("F2 / F3", "Add / edit, in the page"),
            ("F4", "A new job from the selected one"),
            ("F5", "Switch the job or group off / on"),
            ("F7", "A new group (shares its time)"),
            ("Convert to group", "In the job editor: a group of it"),
            ("Enter, ▶ / ▼", "Fold / unfold a group"),
            ("F2 on a group", "A new job in the group"),
            ("Alt+↑ / Alt+↓", "A job's place in its group"),
            ("F8 / Delete", "Remove (a group: ungroup or delete)"),
            ("F9", "Run Now: the job / the group's jobs"),
            ("Run Now", "Records for its length; Then after"),
            ("Esc", "Back to the VFO view"),
        ],
    },
    HelpSection {
        title: "Voice view (Work Area): notches",
        rows: &[
            ("n", "Notch the strongest signal in the channel"),
            ("Left / Right", "Select the previous / next notch"),
            ("Shift+Left/Right", "Move it 10 Hz"),
            ("PgDn / PgUp", "Move it 100 Hz"),
            ("Up / Down", "Wider / narrower"),
            ("Alt+Left/Right", "Narrower / wider"),
            ("Delete", "Remove it"),
            ("Enter, [Notch:ON]", "All notches on / off"),
            ("Channel click", "Select the notch there, or add one"),
            ("Wheel", "Wider / narrower"),
        ],
    },
    HelpSection {
        title: "Voice view in WFM with RDS: the RDS log",
        rows: &[
            ("Up / Down", "Scroll the log (notches: Shift/Alt+arrows)"),
            ("PgUp / PgDn", "Scroll a page"),
            ("Home / End", "Oldest / follow the newest"),
            ("F2", "Save the log (Markdown)"),
            ("F7 or /", "Search every frequency's log; goes there"),
            ("F5 or c", "Copy the song (Artist — Title)"),
            ("F6 or a", "Tune to the next alternative frequency"),
            ("F4 or s", "Scan the FM band; again stops"),
            ("F3 or t", "Log → station table → Regulars"),
            ("F6-F8, o n p", "Regulars: sort / new or gone / period"),
            ("F5 / F6, Enter b", "Table: tune / bookmark the station"),
            ("AF click", "Tune to that frequency"),
        ],
    },
    HelpSection {
        title: "HFDL view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F2 / F5", "Save the message as text / copy it"),
            ("F3 / v", "Messages, aircraft, ground stations"),
            ("F4", "Watch / unwatch the selected aircraft"),
            ("F6 / Enter", "Open / close the message details"),
            ("F7 / /", "Search (all words must match)"),
            ("F8 / f", "Follow the newest / hold the selection"),
            ("F9", "Menu (filters, watch, files, lookups...)"),
            ("Up/Down/PgUp/PgDn", "Move (the detail when it has focus)"),
            ("Home / End", "First / newest"),
            ("n / j / e", "Hide link / joined blocks; alerts only"),
            ("r", "Regulars (aircraft heard on many days)"),
            ("g (Regulars)", "Aircraft / ground stations"),
            ("s / n / p", "Regulars: sort / new, gone / period"),
            ("Enter", "On Aircraft: the aircraft's messages"),
            ("a", "Acknowledge the alert"),
            ("b", "Alert sound on / off"),
            ("Esc", "Clear the search and the alerts filter"),
            ("Tuning", "The VFO on a band center (HFDL bookmarks)"),
        ],
    },
    HelpSection {
        title: "WSJT view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F3 / v", "Next tab: Decodes, Stations, Balloons..."),
            ("F4", "Watch the call selected (bell when heard)"),
            ("F4 (Balloons)", "Balloons to follow (CALL U4B CH)"),
            ("e", "Edit the watch list"),
            ("s / n / p", "Regulars: sort, new or gone, period"),
            ("Enter", "Regulars: its decodes, day last heard"),
            ("Esc", "All calls again (and today)"),
            ("F7 / m", "Modes: all, FT8, FT4, WSPR..."),
            ("F8 / f", "Follow the newest / hold the selection"),
            ("Up/Down/PgUp/PgDn", "Move"),
            ("Home / End", "First / newest"),
            ("c", "CQs only"),
            ("w", "Watched calls only"),
            ("b", "Bell on / off"),
        ],
    },
    HelpSection {
        title: "NAVTEX view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F2 / F5", "Save the message as text / copy it"),
            ("F3 / v", "Live text on / off"),
            ("F6 / Enter", "Open / close the message"),
            ("F7 / /", "Search (all words must match)"),
            ("F8 / f", "Follow the newest / hold the selection"),
            ("F9", "Menu (filters, location, bookmarks...)"),
            ("Up/Down/PgUp/PgDn", "Move (the message when it has focus)"),
            ("Home / End", "First / newest"),
            ("p / n", "Previous / next day"),
            ("s / d", "Safety only (A B D L) / search and rescue"),
            ("x / e", "Hide free text; every copy of repeats"),
            ("r", "Reverse the tones"),
            ("g", "Regulars (stations heard on many days)"),
            ("s / n / p", "Regulars: sort / new, gone / period"),
            ("a", "Acknowledge the alert"),
            ("b", "Alert sound on / off"),
            ("Esc", "Clear the search and the filters"),
            ("Tuning", "Assigned frequency (NAVTEX bookmarks)"),
        ],
    },
    HelpSection {
        title: "DSC view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F2 / F5", "Save the message as text / copy it"),
            ("F3", "Detail beside / below the list"),
            ("F6 / Enter", "Open / close the message details"),
            ("F7 / /", "Search (all words must match)"),
            ("F8 / f", "Follow the newest / hold the selection"),
            ("F9", "Menu (Tools: location, aprs.fi lookup...)"),
            ("Up/Down/PgUp/PgDn", "Move (the detail when it has focus)"),
            ("Home / End", "First / newest message"),
            ("d", "Distress and urgency only"),
            ("a", "Acknowledge the alert"),
            ("b", "Alert sound on / off"),
            ("Esc", "Clear the search and the filter"),
            ("Tab", "Messages, details, then the next region"),
            ("r", "Regulars (stations heard on many days)"),
            ("s / n / p", "Regulars: sort / new, gone / period"),
            ("Enter (Regulars)", "That station's messages today"),
            ("w", "Watch the station (banner when heard)"),
        ],
    },
    HelpSection {
        title: "FAX view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F2", "Save the picture shown, free its memory"),
            ("F3", "Real picture (Kitty...) / half blocks"),
            ("F4 / F5", "Clock - / + (Auto goes off)"),
            ("F6", "Auto slant on / off"),
            ("F7 / F8", "Older / newer picture (also Left/Right)"),
            ("F9", "Menu"),
            ("Up/Down/PgUp/PgDn", "Scroll the picture (holds it)"),
            ("Home / End", "Oldest lines / follow the newest"),
            ("s / 0", "Clock step 0.1 / 1 ppm; to 0"),
            ("c", "Clear the picture received: start afresh"),
        ],
    },
    HelpSection {
        title: "Digital view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F2", "Save the session as Markdown"),
            ("F3", "Next mode (MFSK-4 ... MFSK-128L)"),
            ("F4", "Sideband: Upper / Lower / Both (AM)"),
            ("F5 / F6", "AFC / RSID on or off"),
            ("F7 / F8", "Squelch - / + 5 (0 = off)"),
            ("F9", "Menu"),
            ("Waterfall click", "Set the carrier there"),
            ("Up/Down/PgUp/PgDn", "Scroll the text (holds it)"),
            ("Home / End", "Oldest text / follow the newest"),
            ("Left / Right", "Older / newer picture"),
            ("c", "Clear the text and pictures"),
        ],
    },
    HelpSection {
        title: "RTTY view (Work Area)",
        rows: &[
            ("F1", "This help"),
            ("F2", "Save the entry / the live text"),
            ("F3", "Next baud / shift pair"),
            ("F4 / F5", "Reverse (mark below space) / AFC"),
            ("F6", "Add a pair (menu Pairs: remove it)"),
            ("F7 / F8", "Squelch - / + 1 dB S/N (0 = off)"),
            ("F9", "Menu (also unshift on space)"),
            ("Tuning", "VFO between the tones"),
            ("v", "Messages / Live text"),
            ("r", "Regulars (stations heard on many days)"),
            ("s / n / p", "Regulars: sort / new, gone / period"),
            ("p / n", "Previous / next day"),
            ("Tab", "The list / the entry's text"),
            ("Up/Down/PgUp/PgDn", "Move in the list / the text"),
            ("Home / End", "First / newest (follow)"),
            ("c", "Clear the live text"),
        ],
    },
    HelpSection {
        title: "Editor forms and prompts",
        rows: &[
            ("Tab / Up / Down", "Next / previous field"),
            ("Enter", "Edit the field / press the button"),
            ("Esc", "Revert the field; again: cancel"),
            ("(any key)", "Is text while a form is open"),
        ],
    },
    HelpSection {
        title: "Mouse",
        rows: &[
            ("Click", "Focus, select and activate a control"),
            ("Click a digit", "Edit that frequency digit"),
            ("Click spectrum", "Tune there (also the waterfall)"),
            ("Wheel spectrum", "Move it by the Step (Center: tune)"),
            ("  in Pan", "The VFOs move with the spectrum"),
            ("  in Free", "The VFOs stay where they are"),
            ("Shift/Alt+wheel", "Tune the VFO by its Step"),
            ("Ctrl+wheel", "Zoom the spectrum (100% up)"),
            ("Wheel", "Change the selected control"),
            ("Wheel elsewhere", "Scroll the left panel"),
            ("Click a label", "Tune that bookmark (strip)"),
            ("Shift+drag", "Terminal text selection"),
        ],
    },
];

/// Width of the keys column.
const KEY_COL: usize = 17;
/// Popup width (borders included), clamped to the screen.
const WIDTH: u16 = 62;

/// A rendered help line: a section heading, a key row, or a blank spacer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelpLine {
    Heading(&'static str),
    Row(&'static str, &'static str),
    Blank,
}

/// The help content flattened into lines (blank line between sections),
/// then the Plugins section (spec 47.5).
pub fn lines() -> Vec<HelpLine> {
    let mut out = Vec::new();
    for (i, s) in SECTIONS.iter().enumerate() {
        if i > 0 {
            out.push(HelpLine::Blank);
        }
        out.push(HelpLine::Heading(s.title));
        out.extend(s.rows.iter().map(|(k, d)| HelpLine::Row(k, d)));
    }
    out.push(HelpLine::Blank);
    out.push(HelpLine::Heading("Plugins"));
    out.extend(plugin_rows().iter().map(|(k, d)| HelpLine::Row(k, d)));
    out
}

/// The widest description that fits the popup.
const DESC_COLS: usize = WIDTH as usize - 2 - 1 - KEY_COL;

/// `text` cut to `n` characters (an ellipsis marks the cut).
fn fit(text: &str, n: usize) -> String {
    if text.chars().count() <= n {
        return text.to_string();
    }
    let mut t: String = text.chars().take(n.saturating_sub(1)).collect();
    t.push('…');
    t
}

/// The Plugins section's rows for `entries` (id, version, state; the name;
/// the file): what `shellsdr --plugins` prints in full.
pub fn plugin_rows_of(entries: &[crate::vfo::types::plugin::Entry]) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for e in entries {
        let id = if e.id.is_empty() { "?" } else { &e.id };
        rows.push((
            fit(id, KEY_COL),
            fit(&format!("{} {}", e.version, e.state_text()), DESC_COLS),
        ));
        if !e.name.is_empty() {
            rows.push((String::new(), fit(&e.name, DESC_COLS)));
        }
        let file = e.file.file_name().map_or_else(
            || e.file.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        rows.push((String::new(), fit(&file, DESC_COLS)));
        // the type's own keys in its view (0.6.2-b)
        if let Ok(t) = &e.state {
            for (k, d) in &t.describe.help {
                rows.push((fit(&format!(" {k}"), KEY_COL), fit(d, DESC_COLS)));
            }
        }
    }
    if rows.is_empty() {
        rows.push(("(none)".into(), "shellsdr --plugins: the folders".into()));
    }
    rows
}

/// This run's Plugins rows (the plugins are read once).
fn plugin_rows() -> &'static [(&'static str, &'static str)] {
    static ROWS: std::sync::OnceLock<Vec<(&'static str, &'static str)>> =
        std::sync::OnceLock::new();
    ROWS.get_or_init(|| {
        plugin_rows_of(crate::vfo::types::plugin::entries())
            .into_iter()
            .map(|(k, d)| {
                (
                    &*Box::leak(k.into_boxed_str()),
                    &*Box::leak(d.into_boxed_str()),
                )
            })
            .collect()
    })
}

/// The open help popup: its scroll position and the screen it was last
/// drawn on (set by `reconcile` each frame, so key handling can clamp and
/// page without knowing the terminal size).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HelpView {
    /// Lines hidden above the top of the popup.
    pub scroll: u16,
    /// The full screen area of the last frame.
    pub area: Rect,
}

impl HelpView {
    /// Scroll by `delta` lines, clamped to `0..=max_scroll`.
    pub fn scroll_by(&mut self, delta: i32) {
        let max = i32::from(max_scroll(self.area));
        self.scroll = (i32::from(self.scroll) + delta).clamp(0, max) as u16;
    }

    /// Scroll a page (the popup's inner height) down / up.
    pub fn page(&mut self, down: bool) {
        let n = i32::from(popup_rect(self.area).height.saturating_sub(2).max(1));
        self.scroll_by(if down { n } else { -n });
    }

    /// Jump to the top / bottom.
    pub fn home(&mut self) {
        self.scroll = 0;
    }

    pub fn end(&mut self) {
        self.scroll = max_scroll(self.area);
    }

    /// Record the screen size and keep the scroll valid after a resize.
    pub fn reconcile(&mut self, area: Rect) {
        self.area = area;
        self.scroll = self.scroll.min(max_scroll(area));
    }
}

/// The popup's on-screen rectangle inside `area` (centered).
pub fn popup_rect(area: Rect) -> Rect {
    let w = WIDTH.min(area.width);
    let want_h = (lines().len() as u16).saturating_add(2);
    let h = want_h.min(area.height);
    let x = area.x + (area.width - w) / 2;
    let y = area.y + (area.height - h) / 2;
    Rect::new(x, y, w, h)
}

/// The largest useful scroll offset for the popup in `area`.
pub fn max_scroll(area: Rect) -> u16 {
    let inner_h = popup_rect(area).height.saturating_sub(2);
    (lines().len() as u16).saturating_sub(inner_h)
}

/// Draw the help popup over `area`; returns its frame rect (for hit tests).
pub fn render_help(view: &HelpView, area: Rect, theme: &Theme, buf: &mut Buffer) -> Rect {
    let rect = popup_rect(area);
    Clear.render(rect, buf);
    let all = lines();
    let inner_h = rect.height.saturating_sub(2);
    let more_below = usize::from(view.scroll) + usize::from(inner_h) < all.len();
    let hint = match (view.scroll > 0, more_below) {
        (false, false) => "",
        (false, true) => " ↓ more ",
        (true, false) => " ↑ more ",
        (true, true) => " ↑↓ more ",
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true))
        .title(" Help: keys ")
        .title_bottom(Line::from(format!("{hint}Esc/?/Enter close ")).right_aligned());
    let inner = block.inner(rect);
    block.render(rect, buf);

    let heading = theme
        .text_style()
        .fg(theme.accent)
        .add_modifier(Modifier::BOLD);
    for (row, line) in all
        .iter()
        .skip(usize::from(view.scroll))
        .take(usize::from(inner.height))
        .enumerate()
    {
        let l = match line {
            HelpLine::Heading(t) => Line::from(Span::styled(*t, heading)),
            HelpLine::Row(k, d) => Line::from(vec![
                Span::styled(format!(" {k:<KEY_COL$}"), theme.text_style()),
                Span::styled(*d, theme.dim_style()),
            ]),
            HelpLine::Blank => Line::default(),
        };
        buf.set_line(inner.x, inner.y + row as u16, &l, inner.width);
    }
    rect
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Vec<&'static str> {
        SECTIONS
            .iter()
            .flat_map(|s| s.rows.iter().map(|(k, _)| *k))
            .collect()
    }

    #[test]
    fn every_global_accelerator_is_listed() {
        let k = keys();
        for key in [
            "?", "q", "Space", "m", "[", "]", "c", "t", "T", "w", "l", "/", "a", "z", "A",
        ] {
            assert!(k.contains(&key), "help is missing {key:?}");
        }
        for key in [
            ", / .",
            "< / >",
            "+ / -",
            "PgUp / PgDn",
            "Tab / Shift+Tab",
            "Ctrl+Shift+←/→",
            "v / V",
        ] {
            assert!(k.contains(&key), "help is missing {key:?}");
        }
    }

    #[test]
    fn the_plugins_section_closes_the_help_and_says_where_to_look() {
        let all = lines();
        let at = all
            .iter()
            .position(|l| *l == HelpLine::Heading("Plugins"))
            .unwrap();
        assert_eq!(at, all.len() - 2, "the last section");
        assert_eq!(
            all[at + 1],
            HelpLine::Row("(none)", "shellsdr --plugins: the folders")
        );
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit("abc", 4), "abc");
    }

    #[test]
    fn rows_fit_the_popup() {
        // Leading space + key column + description must fit inside borders.
        for (k, d) in SECTIONS.iter().flat_map(|s| s.rows.iter()) {
            assert!(k.chars().count() <= KEY_COL, "key too long: {k}");
            let w = 1 + KEY_COL + d.chars().count();
            assert!(w <= usize::from(WIDTH - 2), "row too wide: {k} {d}");
        }
    }

    #[test]
    fn scroll_is_clamped_to_the_content() {
        let small = Rect::new(0, 0, 80, 20);
        let mut v = HelpView::default();
        v.reconcile(small);
        v.scroll_by(-5);
        assert_eq!(v.scroll, 0);
        v.scroll_by(1000);
        assert_eq!(v.scroll, max_scroll(small));
        assert!(v.scroll > 0, "content is taller than a 20-row screen");
        v.home();
        v.page(true);
        assert_eq!(v.scroll, 18, "a page is the inner height");
        v.end();
        assert_eq!(v.scroll, max_scroll(small));
        // A tall screen shows everything: nothing to scroll.
        v.reconcile(Rect::new(0, 0, 80, 400));
        assert_eq!(v.scroll, 0);
    }

    #[test]
    fn popup_is_centered_and_fits_tiny_screens() {
        let r = popup_rect(Rect::new(0, 0, 30, 5));
        assert_eq!((r.width, r.height), (30, 5));
        let r = popup_rect(Rect::new(0, 0, 100, 200));
        assert_eq!(r.width, WIDTH);
        assert_eq!(r.x, (100 - WIDTH) / 2);
    }
}
