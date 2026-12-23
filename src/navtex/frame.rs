//! Messages and free text out of the receiver's character stream (spec
//! 34.3). A message runs from `ZCZC B1B2B3B4` to `NNNN` (or to the next
//! `ZCZC`, a silence, or a size limit); text outside a message is a free
//! text run, kept when it has some substance (a station sending long
//! bulletins in SITOR-B without NAVTEX framing, like Olympia Radio's).

/// A message still open after this long without characters is closed (s).
pub const MESSAGE_GAP_S: f64 = 30.0;
/// A free text run ends after this long without characters (s).
pub const TEXT_GAP_S: f64 = 60.0;
/// A message is closed at this many characters.
pub const MESSAGE_MAX: usize = 20_000;
/// A free text run is closed at this many characters.
pub const TEXT_MAX: usize = 200_000;
/// A free text run needs this many letters or digits to be kept.
pub const TEXT_MIN_ALNUM: usize = 20;
/// The live text keeps this many characters.
pub const LIVE_MAX: usize = 4_000;
/// The header is read from at most this many characters after `ZCZC`.
const HEADER_MAX: usize = 12;

/// What a closed unit is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A NAVTEX message (`ZCZC` ... `NNNN`).
    Message,
    /// Free SITOR-B text.
    Text,
}

/// A closed message or free text run.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub kind: Kind,
    /// When it started and when its last character came (UTC s).
    pub start: f64,
    pub end: f64,
    /// B1 B2 B3 B4 as received (`*` for an unreadable one); empty for text.
    pub id: String,
    /// The transmitter letter, the subject, the serial (None: unreadable).
    pub b1: Option<char>,
    pub b2: Option<char>,
    pub nr: Option<u8>,
    /// `NNNN` was seen.
    pub complete: bool,
    /// The text: a message's body (after the header line, before `NNNN`),
    /// or the whole free text run. Lines end in `\n`.
    pub text: String,
    /// The sender's call after `DE` and what follows it (free text).
    pub de: Option<String>,
    pub title: Option<String>,
}

impl Frame {
    /// Characters shown as `*` (unreadable).
    pub fn lost(&self) -> usize {
        self.text.chars().filter(|&c| c == '*').count()
    }

    /// Characters other than white space.
    pub fn chars(&self) -> usize {
        self.text.chars().filter(|c| !c.is_whitespace()).count()
    }
}

/// The header B1 B2 B3 B4 from what followed `ZCZC`: (id, b1, b2, nr).
/// fldigi's rule (a space, two letters or digits, two digits, the end of
/// the line), loosened: `*` stands for an unreadable character.
pub fn parse_header(after: &str) -> (String, Option<char>, Option<char>, Option<u8>) {
    let id: String = after
        .trim_start_matches([' ', '\n'])
        .chars()
        .take_while(|c| !c.is_whitespace())
        .take(4)
        .collect();
    let c: Vec<char> = id.chars().collect();
    let letter = |i: usize| {
        c.get(i)
            .copied()
            .filter(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit())
    };
    let b1 = letter(0).filter(char::is_ascii_uppercase);
    let b2 = letter(1);
    let nr = match (c.get(2), c.get(3)) {
        (Some(a), Some(b)) if a.is_ascii_digit() && b.is_ascii_digit() => {
            Some((*a as u8 - b'0') * 10 + (*b as u8 - b'0'))
        }
        _ => None,
    };
    (id, b1, b2, nr)
}

/// The sender of a free text: the call after the first `DE`, and the rest
/// of that line after the call's repeats (`CQ CQ CQ DE SVO SVO SVO NW
/// PRESS ;` gives `SVO` and `NW PRESS`).
pub fn find_de(text: &str) -> Option<(String, Option<String>)> {
    for line in text.lines().take(40) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let Some(i) = words.iter().position(|w| *w == "DE") else {
            continue;
        };
        let call = words.get(i + 1)?;
        let ok = (2..=7).contains(&call.len())
            && call
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && call.chars().any(|c| c.is_ascii_uppercase());
        if !ok {
            continue;
        }
        let rest: Vec<&str> = words[i + 1..]
            .iter()
            .skip_while(|w| *w == call)
            .copied()
            .collect();
        let title = rest
            .join(" ")
            .trim_matches(|c: char| c == ';' || c == '.' || c.is_whitespace())
            .to_string();
        return Some((call.to_string(), (!title.is_empty()).then_some(title)));
    }
    None
}

/// The state of the unit being read.
#[derive(Debug, Clone, PartialEq)]
enum Open {
    /// Outside a message: a free text run (maybe empty).
    Text,
    /// After `ZCZC`, reading the header.
    Header { after: String },
    /// In a message's body.
    Body {
        id: String,
        b1: Option<char>,
        b2: Option<char>,
        nr: Option<u8>,
    },
}

/// The framer: characters in, closed messages and free text out.
#[derive(Debug, Clone)]
pub struct Framer {
    open: Open,
    /// The text of the open unit.
    buf: String,
    /// When the open unit started (its `ZCZC`, or the first kept character
    /// of a free text run) and when the last character came.
    start: Option<f64>,
    last: f64,
    live: String,
    /// Where in `live` the text not yet in the list starts (0.6.40-b):
    /// moved on when a unit is closed and kept, or a mark is written.
    since: usize,
    /// When the first visible character after `since` came.
    since_t: Option<f64>,
}

impl Default for Framer {
    fn default() -> Self {
        Self {
            open: Open::Text,
            buf: String::new(),
            start: None,
            last: 0.0,
            live: String::new(),
            since: 0,
            since_t: None,
        }
    }
}

impl Framer {
    /// The last characters received, whatever they were part of.
    pub fn live(&self) -> &str {
        &self.live
    }

    /// The message being received: (id, body so far), if one is open.
    pub fn receiving(&self) -> Option<(&str, &str)> {
        match &self.open {
            Open::Body { id, .. } => Some((id, &self.buf)),
            Open::Header { .. } => Some(("", "")),
            Open::Text => None,
        }
    }

    /// The unit being read: its kind, its id (a message's header) and its
    /// text so far, and when it started; None outside a message before a
    /// free text run has anything kept (RTTY's list shows it as it grows).
    pub fn open_unit(&self) -> Option<(Kind, &str, &str, f64)> {
        let start = self.start?;
        match &self.open {
            Open::Text => Some((Kind::Text, "", self.buf.as_str(), start)),
            Open::Header { .. } => Some((Kind::Message, "", "", start)),
            Open::Body { id, .. } => Some((Kind::Message, id.as_str(), self.buf.as_str(), start)),
        }
    }

    /// Characters that came at `t` (UTC s); returns what they closed.
    pub fn push(&mut self, text: &str, t: f64) -> Vec<Frame> {
        let mut out = Vec::new();
        for ch in text.chars() {
            let ch = match ch {
                '\r' => continue,
                // the bell: French stations send it for an apostrophe
                '\u{7}' => '\'',
                c => c,
            };
            self.live.push(ch);
            self.last = t;
            if self.since_t.is_none() && !ch.is_whitespace() && ch != '*' {
                self.since_t = Some(t);
            }
            match &mut self.open {
                Open::Header { after } => {
                    after.push(ch);
                    let words = after.split_whitespace().count();
                    let done = (ch == '\n' && !after.trim().is_empty())
                        || (words >= 1 && ch == ' ' && after.trim().len() >= 4)
                        || after.chars().count() >= HEADER_MAX;
                    if done {
                        let (id, b1, b2, nr) = parse_header(after);
                        self.open = Open::Body { id, b1, b2, nr };
                        self.buf.clear();
                    }
                }
                Open::Body { .. } => {
                    self.buf.push(ch);
                    if self.buf.ends_with("NNNN") {
                        let n = self.buf.len() - 4;
                        self.buf.truncate(n);
                        out.extend(self.close(true));
                    } else if self.buf.ends_with("ZCZC") {
                        let n = self.buf.len() - 4;
                        self.buf.truncate(n);
                        out.extend(self.close(false));
                        self.start_header(t);
                    } else if self.buf.len() >= MESSAGE_MAX {
                        out.extend(self.close(false));
                    }
                }
                Open::Text => {
                    if self.start.is_none() && (ch.is_whitespace() || ch == '*') {
                        // nothing kept yet: idle stars and line feeds
                    } else {
                        if self.start.is_none() {
                            self.start = Some(t);
                        }
                        self.buf.push(ch);
                    }
                    if self.live.ends_with("ZCZC") {
                        if self.buf.ends_with("ZCZC") {
                            let n = self.buf.len() - 4;
                            self.buf.truncate(n);
                        }
                        out.extend(self.close(false));
                        self.start_header(t);
                    } else if self.buf.len() >= TEXT_MAX {
                        out.extend(self.close(false));
                    }
                }
            }
        }
        if self.live.len() > LIVE_MAX {
            let cut = self.live.len() - LIVE_MAX;
            let cut = (cut..self.live.len())
                .find(|&i| self.live.is_char_boundary(i))
                .unwrap_or(self.live.len());
            self.live.drain(..cut);
            self.since = self.since.saturating_sub(cut);
        }
        out
    }

    /// The clock moved to `t` (UTC s): close what has been silent too long.
    pub fn tick(&mut self, t: f64) -> Vec<Frame> {
        let gap = t - self.last;
        let due = match self.open {
            Open::Text => self.start.is_some() && gap > TEXT_GAP_S,
            _ => gap > MESSAGE_GAP_S,
        };
        if due { self.close(false) } else { Vec::new() }
    }

    /// The end of the input: close whatever is open.
    pub fn flush(&mut self) -> Vec<Frame> {
        self.close(false)
    }

    /// Save the live text (0.5.20): close what is open as it is, as `NNNN`
    /// would, and start a new live text; the receiver goes on. With nothing
    /// open (it timed out, or was too short to keep), the live text not yet
    /// in the list is saved as a free text, however short (0.6.40-b). The
    /// live text is left as it is when there was nothing to save.
    pub fn cut(&mut self) -> Vec<Frame> {
        let mut out = self.close(false);
        if out.is_empty() {
            out.extend(self.unsaved());
        }
        if !out.is_empty() {
            self.live.clear();
            self.since = 0;
            self.since_t = None;
        }
        out
    }

    /// The live text not yet in the list, as a free text (None: nothing
    /// but white space and stars).
    fn unsaved(&self) -> Option<Frame> {
        let raw = self.live.get(self.since..).unwrap_or("");
        let keep = raw
            .trim_end_matches(|c: char| c == '*' || c.is_whitespace())
            .len();
        let text = tidy(raw[..keep].trim_start_matches(|c: char| c == '*' || c.is_whitespace()));
        if !text.chars().any(|c| !c.is_whitespace() && c != '*') {
            return None;
        }
        let (de, title) = match find_de(&text) {
            Some((d, t)) => (Some(d), t),
            None => (None, None),
        };
        Some(Frame {
            kind: Kind::Text,
            start: self.since_t.unwrap_or(self.last),
            end: self.last,
            id: String::new(),
            b1: None,
            b2: None,
            nr: None,
            complete: false,
            text,
            de,
            title,
        })
    }

    /// A line of its own in the live text, saying what became of what came
    /// before it (in the list, a copy...): the text before it is not
    /// saved again by [`Framer::cut`] (0.6.40-b).
    pub fn mark(&mut self, note: &str) {
        if !self.live.is_empty() && !self.live.ends_with('\n') {
            self.live.push('\n');
        }
        self.live.push_str(note);
        self.live.push('\n');
        self.since = self.live.len();
        self.since_t = None;
    }

    /// What closing now would give, the framer left as it is (kept on disk
    /// against a crash, 0.5.20).
    pub fn peek(&self) -> Option<Frame> {
        if self.open == Open::Text && self.start.is_none() {
            return None;
        }
        self.clone().close(false).pop()
    }

    fn start_header(&mut self, t: f64) {
        self.open = Open::Header {
            after: String::new(),
        };
        self.buf.clear();
        self.start = Some(t);
    }

    /// Close the open unit; a free text run without substance is dropped.
    fn close(&mut self, complete: bool) -> Vec<Frame> {
        let open = std::mem::replace(&mut self.open, Open::Text);
        let mut text = std::mem::take(&mut self.buf);
        let start = self.start.take().unwrap_or(self.last);
        if !complete {
            // the stars of a station going away
            let keep = text
                .trim_end_matches(|c: char| c == '*' || c.is_whitespace())
                .len();
            text.truncate(keep);
        }
        let text = tidy(&text);
        let kept = self.live.len();
        let frame = match open {
            Open::Text => {
                let alnum = text.chars().filter(char::is_ascii_alphanumeric).count();
                if alnum < TEXT_MIN_ALNUM {
                    return Vec::new();
                }
                let (de, title) = match find_de(&text) {
                    Some((d, t)) => (Some(d), t),
                    None => (None, None),
                };
                Frame {
                    kind: Kind::Text,
                    start,
                    end: self.last,
                    id: String::new(),
                    b1: None,
                    b2: None,
                    nr: None,
                    complete: false,
                    text,
                    de,
                    title,
                }
            }
            Open::Header { after } => {
                let (id, b1, b2, nr) = parse_header(&after);
                Frame {
                    kind: Kind::Message,
                    start,
                    end: self.last,
                    id,
                    b1,
                    b2,
                    nr,
                    complete: false,
                    text: String::new(),
                    de: None,
                    title: None,
                }
            }
            Open::Body { id, b1, b2, nr } => Frame {
                kind: Kind::Message,
                start,
                end: self.last,
                id,
                b1,
                b2,
                nr,
                complete,
                text,
                de: None,
                title: None,
            },
        };
        self.since = kept;
        self.since_t = None;
        vec![frame]
    }
}

/// The text as kept: no leading blank lines, no trailing white space on
/// lines or at the end, a final line feed.
fn tidy(text: &str) -> String {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let first = lines
        .iter()
        .position(|l| !l.is_empty())
        .unwrap_or(lines.len());
    let last = lines
        .iter()
        .rposition(|l| !l.is_empty())
        .map_or(first, |i| i + 1);
    let mut out = lines[first..last].join("\n");
    if !out.is_empty() {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_live_text_is_saved_on_request_and_reception_goes_on() {
        let mut f = Framer::default();
        let t = 1_000.0;
        assert!(f.peek().is_none());
        assert!(
            feed(
                &mut f,
                "CQ CQ CQ DE SVO SVO SVO NW PRESS\nATHENS NEWS OF THE DAY\n",
                t
            )
            .is_empty()
        );
        let p = f.peek().expect("open");
        assert_eq!(p.kind, Kind::Text);
        assert!(
            f.receiving().is_none() && f.open_unit().is_some(),
            "peek leaves it open"
        );
        let got = f.cut();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].text, p.text);
        assert_eq!(got[0].de.as_deref(), Some("SVO"));
        assert!(f.live().is_empty() && f.open_unit().is_none());
        // a message in the middle: saved as incomplete, the next one framed
        feed(&mut f, "ZCZC EA65\nMONDOLFO RADIO\n", t + 100.0);
        let got = f.cut();
        assert_eq!((got[0].id.as_str(), got[0].complete), ("EA65", false));
        let got = feed(&mut f, "ZCZC EA66\nMONDOLFO RADIO\nNNNN\n", t + 200.0);
        assert!(got.iter().any(|g| g.id == "EA66" && g.complete));
        assert!(f.cut().is_empty(), "nothing left");
    }

    #[test]
    fn cut_after_a_close_saves_only_the_text_not_in_the_list() {
        let mut f = Framer::default();
        let t = 1_000.0;
        let got = feed(&mut f, "ZCZC EA66\nMONDOLFO RADIO\nNNNN\n", t);
        assert_eq!(got.len(), 1);
        // nothing after it: nothing to save, the live text stays
        let live = f.live().to_string();
        assert!(f.cut().is_empty());
        assert_eq!(f.live(), live);
        // stars and a short run, dropped by the silence, saved by hand
        feed(&mut f, "****\nOK TNX", t + 10.0);
        assert!(f.tick(t + 100.0).is_empty(), "too short to keep");
        let got = f.cut();
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].kind, got[0].text.as_str()),
            (Kind::Text, "OK TNX\n")
        );
        assert_eq!(got[0].start, t + 10.0 + 5.0 * 0.14, "its first letter");
        assert!(f.live().is_empty());
        // a mark: what came before it is not saved again
        feed(&mut f, "QRU", t + 200.0);
        f.mark("-- noted --");
        assert!(f.cut().is_empty());
        assert_eq!(f.live(), "QRU\n-- noted --\n");
    }

    fn feed(f: &mut Framer, text: &str, t: f64) -> Vec<Frame> {
        // a character every 0.14 s, as on the air
        let mut out = Vec::new();
        for (i, ch) in text.chars().enumerate() {
            out.extend(f.push(&ch.to_string(), t + i as f64 * 0.14));
        }
        out
    }

    #[test]
    fn a_message_is_framed_from_zczc_to_nnnn() {
        let mut f = Framer::default();
        let got = feed(
            &mut f,
            "**\n\nZCZC FA12\r\n121200 UTC NOV\r\nGALE WARNING NORTH SEA\r\nNNNN\r\n",
            1000.0,
        );
        assert_eq!(got.len(), 1, "{got:?}");
        let m = &got[0];
        assert_eq!(m.kind, Kind::Message);
        assert_eq!(
            (m.id.as_str(), m.b1, m.b2, m.nr),
            ("FA12", Some('F'), Some('A'), Some(12))
        );
        assert!(m.complete);
        assert_eq!(m.text, "121200 UTC NOV\nGALE WARNING NORTH SEA\n");
        // the start is the end of its ZCZC
        assert!(
            (m.start - (1000.0 + 7.0 * 0.14)).abs() < 1e-9,
            "{}",
            m.start
        );
        assert_eq!(m.lost(), 0);
        assert!(f.receiving().is_none());
        assert!(f.live().contains("GALE WARNING"));
    }

    #[test]
    fn broken_headers_keep_what_is_readable() {
        assert_eq!(
            parse_header(" EE39\n"),
            ("EE39".into(), Some('E'), Some('E'), Some(39))
        );
        assert_eq!(
            parse_header(" F*12\n"),
            ("F*12".into(), Some('F'), None, Some(12))
        );
        assert_eq!(
            parse_header(" *A1*\n"),
            ("*A1*".into(), None, Some('A'), None)
        );
        assert_eq!(parse_header("\n"), (String::new(), None, None, None));
    }

    #[test]
    fn a_new_zczc_or_a_silence_closes_a_message_incomplete() {
        let mut f = Framer::default();
        let got = feed(&mut f, "ZCZC OB07\nFIRST PASS\nZCZC OB08\nSECOND", 0.0);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].id, "OB07");
        assert!(!got[0].complete);
        assert_eq!(got[0].text, "FIRST PASS\n");
        assert_eq!(f.receiving().map(|r| r.0), Some("OB08"));
        let last = 36.0 * 0.14;
        assert!(f.tick(last + MESSAGE_GAP_S - 1.0).is_empty());
        let got = f.tick(last + MESSAGE_GAP_S + 1.0);
        assert_eq!(got.len(), 1);
        assert_eq!(
            (got[0].id.as_str(), got[0].text.as_str()),
            ("OB08", "SECOND\n")
        );
    }

    #[test]
    fn the_stars_of_a_station_going_away_are_not_kept() {
        let mut f = Framer::default();
        feed(&mut f, "ZCZC LA01\nWRECK IN POSITION\n****", 0.0);
        let got = f.flush();
        assert_eq!(got[0].text, "WRECK IN POSITION\n");
        // stars inside the text are counted
        let mut f = Framer::default();
        let got = feed(&mut f, "ZCZC LA02\nWR*CK IN P*SITION\nNNNN", 0.0);
        assert_eq!(got[0].lost(), 2);
        assert_eq!(got[0].chars(), 15);
    }

    #[test]
    fn free_text_is_one_record_with_its_sender() {
        let mut f = Framer::default();
        let press = "PRESS PRESS PRESS PRESS PRESS\n\nCQ CQ CQ DE SVO SVO SVO NW PRESS ;\n\nYPOYRGEIO NAYTILIAS KAI NHSIOTIKHS POLITIKHS\nPEMPTH 01 DEKEMBRIOY 2022\n";
        let got = feed(&mut f, &format!("**\n{press}"), 21_600.0);
        assert!(got.is_empty(), "still open: {got:?}");
        let got = f.tick(21_600.0 + 200.0 * 0.14 + TEXT_GAP_S + 1.0);
        assert_eq!(got.len(), 1);
        let t = &got[0];
        assert_eq!(t.kind, Kind::Text);
        assert_eq!(t.de.as_deref(), Some("SVO"));
        assert_eq!(t.title.as_deref(), Some("NW PRESS"));
        assert!(t.text.starts_with("PRESS PRESS"), "{:?}", t.text);
        assert!(t.text.ends_with("DEKEMBRIOY 2022\n"));
        assert!((t.start - (21_600.0 + 3.0 * 0.14)).abs() < 1e-9);
    }

    #[test]
    fn noise_fragments_are_not_kept_as_text() {
        let mut f = Framer::default();
        feed(&mut f, "*K*\nQ**T E**\n", 0.0);
        assert!(f.tick(1000.0).is_empty());
        assert!(f.flush().is_empty());
    }

    #[test]
    fn text_before_a_message_is_closed_by_its_zczc() {
        let mut f = Framer::default();
        let got = feed(
            &mut f,
            "CQ DE UAT UAT MOSCOW RADIO NAVAREA XIII\nZCZC MA01\nTEXT\nNNNN",
            0.0,
        );
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].kind, Kind::Text);
        assert_eq!(got[0].de.as_deref(), Some("UAT"));
        assert_eq!(got[0].text, "CQ DE UAT UAT MOSCOW RADIO NAVAREA XIII\n");
        assert_eq!(got[1].id, "MA01");
        assert!(got[1].complete);
    }

    #[test]
    fn the_size_limits_close_a_unit() {
        let mut f = Framer::default();
        let body = "A".repeat(MESSAGE_MAX + 10);
        let got = f.push(&format!("ZCZC FA12\n{body}"), 0.0);
        assert_eq!(got.len(), 1);
        assert!(!got[0].complete);
        assert_eq!(
            got[0].text.len(),
            MESSAGE_MAX + 1,
            "the body and its line feed"
        );
        assert!(f.live().len() <= LIVE_MAX);
    }

    #[test]
    fn the_bell_is_an_apostrophe() {
        let mut f = Framer::default();
        let got = feed(&mut f, "ZCZC SA01\nL\u{7}ILE D\u{7}OUESSANT\nNNNN", 0.0);
        assert_eq!(got[0].text, "L'ILE D'OUESSANT\n");
    }
}
