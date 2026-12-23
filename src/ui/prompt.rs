//! Modal single-line text prompt (pure model + render helper).
//!
//! Step 7. A titled one-field dialog with visible [OK] and [Cancel] buttons,
//! used to name a new bookmark list or rename one. While it is open every
//! printable key is text (no accelerators), ENTER confirms and Esc cancels;
//! the buttons and the field are clickable. A validation error from the
//! caller is shown under the field and keeps the prompt open. A folder's
//! prompt (0.4.42) also has `[Browse…]` (F3): the folder dialog, whose
//! choice comes back into the field.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Widget};

use crate::ui::text_input::TextInput;
use crate::ui::theme::Theme;

/// A text prompt dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextPrompt {
    pub title: String,
    pub input: TextInput,
    /// Error from the last confirm attempt.
    pub error: Option<String>,
    /// Lines of help (`?`, 0.6.15-b): a token or heading and its text; an
    /// empty token continues the line above. Empty: no help.
    pub help: Vec<(String, String)>,
    /// The help frame is open.
    pub show_help: bool,
}

impl TextPrompt {
    pub fn new(title: impl Into<String>, initial: impl Into<String>) -> Self {
        let mut input = TextInput::new(initial);
        input.select_all();
        Self {
            title: title.into(),
            input,
            error: None,
            help: Vec::new(),
            show_help: false,
        }
    }

    /// With a help list, opened by `?`.
    pub fn with_help(mut self, help: &[(&str, &str)]) -> Self {
        self.help = help
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect();
        self
    }

    /// `?` opens and closes the help (true when the prompt has help).
    pub fn toggle_help(&mut self) -> bool {
        if self.help.is_empty() {
            return false;
        }
        self.show_help = !self.show_help;
        true
    }
}

/// On-screen parts of a drawn prompt (for mouse hit-testing).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PromptHits {
    pub frame: Rect,
    pub field: Rect,
    pub ok: Rect,
    pub cancel: Rect,
    /// `[Browse…]` (a folder's prompt only; empty otherwise).
    pub browse: Rect,
}

/// Width of the prompt box.
const PROMPT_WIDTH: u16 = 44;

/// Render `p` centered in `area`.
pub fn render_prompt(
    p: &TextPrompt,
    browse: bool,
    area: Rect,
    theme: &Theme,
    buf: &mut Buffer,
) -> PromptHits {
    let w = PROMPT_WIDTH.min(area.width);
    let h = 6u16.min(area.height);
    // with the help open, the prompt and the help are centered as one
    let group = if p.show_help { h + help_height(p) } else { h };
    let rect = Rect::new(
        area.x + area.width.saturating_sub(w) / 2,
        area.y + area.height.saturating_sub(group) / 2,
        w,
        h,
    );
    let mut hits = PromptHits {
        frame: rect,
        ..PromptHits::default()
    };
    Clear.render(rect, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true))
        .title(p.title.clone());
    let inner = block.inner(rect);
    block.render(rect, buf);
    if inner.width < 4 || inner.height < 3 {
        return hits;
    }
    // Row 0: the input, cursor cell reversed.
    let (shown, cur) = p.input.window(inner.width as usize);
    let field_style = theme.field_style(true, true);
    let mut spans = Vec::new();
    for (i, ch) in shown
        .chars()
        .chain(std::iter::repeat(' '))
        .take(inner.width as usize)
        .enumerate()
    {
        let st = if i == cur || (p.input.is_all_selected() && i < shown.chars().count()) {
            field_style.add_modifier(Modifier::REVERSED)
        } else {
            field_style
        };
        spans.push(Span::styled(ch.to_string(), st));
    }
    buf.set_line(inner.x, inner.y, &Line::from(spans), inner.width);
    hits.field = Rect::new(inner.x, inner.y, inner.width, 1);
    // Row 1: error (accent) or hint (dim).
    let help = if p.help.is_empty() { "" } else { ", ? = Help" };
    let (msg, st) = match &p.error {
        Some(e) => (e.clone(), Style::default().fg(theme.accent)),
        None if browse => (
            format!("ENTER = OK, Esc = Cancel, F3 = Browse{help}"),
            theme.dim_style(),
        ),
        None => (format!("ENTER = OK, Esc = Cancel{help}"), theme.dim_style()),
    };
    buf.set_stringn(inner.x, inner.y + 1, msg, inner.width as usize, st);
    // Last row: buttons.
    let y = inner.y + inner.height - 1;
    let ok = "[OK]";
    let cancel = "[Cancel]";
    buf.set_string(inner.x, y, ok, theme.field_style(true, false));
    let cx = inner.x + ok.len() as u16 + 2;
    buf.set_string(cx, y, cancel, theme.field_style(false, false));
    hits.ok = Rect::new(inner.x, y, ok.len() as u16, 1);
    hits.cancel = Rect::new(cx, y, cancel.len() as u16, 1);
    if browse {
        let b = "[Browse…]";
        let bx = cx + cancel.len() as u16 + 2;
        let w = b.chars().count() as u16;
        if bx + w <= inner.x + inner.width {
            buf.set_string(bx, y, b, theme.field_style(false, false));
            hits.browse = Rect::new(bx, y, w, 1);
        }
    }
    if p.show_help {
        render_help(p, rect, area, theme, buf);
    }
    hits
}

fn help_height(p: &TextPrompt) -> u16 {
    p.help.len() as u16 + 4
}

/// The help frame: below the prompt when it fits, else at the top.
fn render_help(p: &TextPrompt, prompt: Rect, area: Rect, theme: &Theme, buf: &mut Buffer) {
    let key_w = p
        .help
        .iter()
        .map(|(k, _)| k.chars().count())
        .max()
        .unwrap_or(0);
    let text_w = p
        .help
        .iter()
        .map(|(_, t)| t.chars().count())
        .max()
        .unwrap_or(0);
    let w = ((key_w + 2 + text_w + 4) as u16).min(area.width);
    let h = help_height(p).min(area.height);
    let below = prompt.y + prompt.height;
    let y = if below + h <= area.y + area.height {
        below
    } else {
        area.y
    };
    let rect = Rect::new(area.x + area.width.saturating_sub(w) / 2, y, w, h);
    Clear.render(rect, buf);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme.border_style(true))
        .title(" Help: ? or Esc closes ");
    let inner = block.inner(rect);
    block.render(rect, buf);
    for (i, (k, t)) in p.help.iter().enumerate() {
        let row = inner.y + 1 + i as u16;
        if row >= inner.y + inner.height {
            break;
        }
        let x = inner.x + 1;
        buf.set_stringn(x, row, k, key_w, theme.field_style(true, false));
        let tx = x + key_w as u16 + 2;
        let room = (inner.x + inner.width).saturating_sub(tx) as usize;
        buf.set_stringn(tx, row, t, room, Style::default());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_title_text_buttons_and_error() {
        let theme = Theme::builtin_default();
        let mut p = TextPrompt::new("New list", "Laivyba");
        p.error = Some("A list named \"Laivyba\" exists".into());
        let area = Rect::new(0, 0, 60, 20);
        let mut buf = Buffer::empty(area);
        let hits = render_prompt(&p, false, area, &theme, &mut buf);
        let text: String = (0..20)
            .flat_map(|y| (0..60).map(move |x| (x, y)))
            .map(|(x, y)| buf[(x, y)].symbol().to_string())
            .collect();
        assert!(text.contains("New list"));
        assert!(text.contains("Laivyba"));
        assert!(text.contains("exists"));
        assert_eq!(buf[(hits.ok.x, hits.ok.y)].symbol(), "[");
        assert_eq!(hits.cancel.width, 8);
        assert!(hits.frame.x <= hits.field.x && hits.field.y > hits.frame.y);
        assert_eq!(hits.browse.width, 0, "no [Browse…] but for a folder");
        let hits = render_prompt(&p, true, area, &theme, &mut buf);
        assert_eq!(buf[(hits.browse.x, hits.browse.y)].symbol(), "[");
        assert!(hits.browse.x > hits.cancel.x);
    }

    #[test]
    fn question_mark_opens_a_help_frame() {
        let theme = Theme::builtin_default();
        let area = Rect::new(0, 0, 90, 40);
        let text = |buf: &Buffer| -> String {
            (0..40)
                .flat_map(|y| (0..90).map(move |x| (x, y)))
                .map(|(x, y)| buf[(x, y)].symbol().to_string())
                .collect()
        };
        let mut plain = TextPrompt::new("New list", "");
        assert!(!plain.toggle_help(), "no help: ? is just a letter");
        let mut buf = Buffer::empty(area);
        render_prompt(&plain, false, area, &theme, &mut buf);
        assert!(!text(&buf).contains("? = Help"));

        let mut p =
            TextPrompt::new("File name", "$t_$f").with_help(crate::record::naming::TOKEN_HELP);
        let mut buf = Buffer::empty(area);
        render_prompt(&p, false, area, &theme, &mut buf);
        let t = text(&buf);
        assert!(t.contains("ENTER = OK, Esc = Cancel, ? = Help"), "{t}");
        assert!(!t.contains("13264kHz"));
        assert!(p.toggle_help() && p.show_help);
        let mut buf = Buffer::empty(area);
        render_prompt(&p, false, area, &theme, &mut buf);
        let t = text(&buf);
        assert!(
            t.contains("? or Esc closes") && t.contains("13264kHz"),
            "{t}"
        );
        assert!(t.contains("noPS") && t.contains("_2, _3"), "{t}");
        assert!(t.contains("$t_$f"), "the input stays visible: {t}");
    }
}
