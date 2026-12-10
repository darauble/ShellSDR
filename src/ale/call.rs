//! Words to calls (spec 60.4, 60.9-3; MIL-STD-188-141B A.5.2.3 to A.5.2.5,
//! A.5.4.2, A.5.7). A frame is a calling cycle (TO, or THRU and REP, with
//! DATA and REP extending each address), a message section (CMD words with
//! DATA and REP) and a conclusion (TIS or TWAS with its address). A sound
//! is a conclusion alone, sent again and again. A frame ends after more
//! than two missing words, or when a calling word follows its conclusion
//! (the answer is a call of its own).

use super::modem::{RxWord, WORD_SAMPLES};
use super::word::{Preamble, Word, is_expanded64};

/// What a call is, for the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    /// A station announcing itself (TWAS / TIS alone).
    Sound,
    /// A call to one or more addresses.
    Call,
    /// A call with an AMD text.
    Amd,
    /// A call carrying a link quality report.
    Lqa,
    /// Words that make no call (a lost start, another protocol).
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Sound => "SOUND",
            Kind::Call => "CALL",
            Kind::Amd => "AMD",
            Kind::Lqa => "LQA",
            Kind::Other => "OTHER",
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        Some(match s {
            "SOUND" => Kind::Sound,
            "CALL" => Kind::Call,
            "AMD" => Kind::Amd,
            "LQA" => Kind::Lqa,
            "OTHER" => Kind::Other,
            _ => return None,
        })
    }
}

/// A link quality report (A.5.4.2, the CMD `a` word): `None` = not
/// measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Lqa {
    /// The caller asks for an LQA in return (KA1).
    pub reply: bool,
    /// Multipath, ms (0 to 6).
    pub mp: Option<u8>,
    /// SINAD, dB (0 to 30).
    pub sinad: Option<u8>,
    /// Split votes of 48 behind the BER figure (table A-XIII, 0 to 30).
    pub ber: Option<u8>,
}

impl Lqa {
    /// From the CMD word's bits W11 to W24.
    pub fn from_word(w: &Word) -> Lqa {
        let b = w.bits();
        let mp = (b >> 10 & 7) as u8;
        let sinad = (b >> 5 & 31) as u8;
        let ber = (b & 31) as u8;
        Lqa {
            reply: b >> 13 & 1 == 1,
            mp: (mp != 7).then_some(mp),
            sinad: (sinad != 31).then_some(sinad),
            ber: (ber != 31).then_some(ber),
        }
    }

    /// The approximate bit error rate of the BER figure (table A-XIII).
    pub fn ber_rate(&self) -> Option<f64> {
        const T: [f64; 31] = [
            0.0, 0.006993, 0.01409, 0.02129, 0.02860, 0.03602, 0.04356, 0.05124, 0.05904, 0.06699,
            0.07508, 0.08333, 0.09175, 0.1003, 0.1091, 0.1181, 0.1273, 0.1368, 0.1464, 0.1564,
            0.1667, 0.1773, 0.1882, 0.1995, 0.2113, 0.2236, 0.2365, 0.2500, 0.2643, 0.2795, 0.3,
        ];
        self.ber.map(|b| T[usize::from(b.min(30))])
    }
}

/// One call as assembled.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Call {
    pub kind: Kind,
    /// The first word's start and the last word's end, in receiver samples.
    pub start: u64,
    pub end: u64,
    /// The calling station (the conclusion's or FROM's address).
    pub from: String,
    /// Concluded with THIS WAS (no answer wanted).
    pub twas: bool,
    /// The called addresses (stuffing `@` removed; `@?@` and the other
    /// special addresses kept as they are).
    pub to: Vec<String>,
    /// AMD texts, in order.
    pub amd: Vec<String>,
    /// A DTM text (A.5.7.3), when one came.
    pub dtm: Option<String>,
    pub lqa: Option<Lqa>,
    /// Other commands, as `CMD` and the characters in hex.
    pub cmds: Vec<String>,
    /// The words as received (`TWAS PLA`), at most `MAX_WORDS`.
    pub words: Vec<String>,
    /// Words received, words with bits corrected, word slots missed.
    pub received: u32,
    pub corrected: u32,
    pub lost: u32,
    /// The mean of the words' SNR, dB.
    pub snr_db: f32,
}

/// Words kept with a call.
pub const MAX_WORDS: usize = 64;

/// Strip the trailing stuff characters of an address.
fn unstuff(s: &str) -> String {
    let t = s.trim_end_matches('@');
    if t.is_empty() {
        s.to_string()
    } else {
        t.to_string()
    }
}

/// Of the versions of an address heard, the one most supported: each
/// counts for itself and for the longer ones it begins (a lost DATA word
/// leaves the first three characters only).
fn best_address(heard: &[(String, u32)]) -> String {
    heard
        .iter()
        .map(|(a, _)| {
            let support: u32 = heard
                .iter()
                .filter(|(b, _)| a.starts_with(b.as_str()))
                .map(|(_, n)| n)
                .sum();
            (support, a.len(), a)
        })
        .max_by_key(|(s, l, _)| (*s, *l))
        .map(|(_, _, a)| a.clone())
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Role {
    To,
    From,
}

/// What follows in the message section.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Msg {
    Amd,
    Dtm,
    Skip,
}

/// The frame being put together.
#[derive(Default, Clone)]
struct Frame {
    words: Vec<RxWord>,
    /// The address being read: role, characters, next extension expected
    /// (DATA after the first word and after REP, REP after DATA).
    addr: Option<(Role, String, Preamble)>,
    to: Vec<String>,
    from: Vec<(String, u32)>,
    twas: bool,
    concluded: bool,
    msg: Option<Msg>,
    amd: Vec<String>,
    dtm: Option<String>,
    lqa: Option<Lqa>,
    cmds: Vec<String>,
    /// DATA or REP words that belong to nothing heard (a frame caught in
    /// the middle).
    stray: u32,
}

impl Frame {
    fn close_addr(&mut self) {
        let Some((role, s, _)) = self.addr.take() else {
            return;
        };
        let a = unstuff(&s);
        match role {
            Role::To => {
                // The scanning call repeats the first word; the leading
                // call has the whole address: keep the longest.
                if let Some(i) = self.to.iter().position(|t| a.starts_with(t.as_str())) {
                    self.to[i] = a;
                } else if !self.to.iter().any(|t| t.starts_with(a.as_str())) {
                    self.to.push(a);
                }
            }
            Role::From => match self.from.iter_mut().find(|(f, _)| *f == a) {
                Some((_, n)) => *n += 1,
                None => self.from.push((a, 1)),
            },
        }
    }

    fn open_addr(&mut self, role: Role, w: &Word) {
        self.close_addr();
        self.msg = None;
        self.addr = Some((role, w.chars_text(), Preamble::Data));
    }

    /// Take a word; false when it starts a new frame instead.
    fn take(&mut self, rx: &RxWord) -> bool {
        let w = rx.word;
        match w.preamble {
            Preamble::To | Preamble::Thru => {
                if self.concluded {
                    return false;
                }
                self.open_addr(Role::To, &w);
            }
            Preamble::Tis | Preamble::Twas => {
                self.open_addr(Role::From, &w);
                self.twas = w.preamble == Preamble::Twas;
                self.concluded = true;
            }
            Preamble::From => self.open_addr(Role::From, &w),
            Preamble::Data | Preamble::Rep => self.extend(&w),
            Preamble::Cmd => self.command(&w),
        }
        self.words.push(*rx);
        true
    }

    /// DATA and REP: an address's next characters, a message's next
    /// characters, or (REP right after a calling word) another address.
    fn extend(&mut self, w: &Word) {
        let text = w.chars_text();
        if let Some((role, s, next)) = &mut self.addr {
            // Stuffing is only in an address's last word (A.5.2.4.3).
            let complete = s.ends_with('@');
            if w.preamble == *next && !complete {
                s.push_str(&text);
                *next = if *next == Preamble::Data {
                    Preamble::Rep
                } else {
                    Preamble::Data
                };
                return;
            }
            if w.preamble == Preamble::Rep
                && *role == Role::To
                && (complete || *next == Preamble::Data)
            {
                let role = *role;
                self.open_addr(role, w);
                return;
            }
            self.close_addr();
        }
        match self.msg {
            Some(Msg::Amd) => {
                if let Some(t) = self.amd.last_mut() {
                    t.push_str(&text);
                }
            }
            Some(Msg::Dtm) => self.dtm.get_or_insert_with(String::new).push_str(&text),
            Some(Msg::Skip) => {}
            None => self.stray += 1,
        }
    }

    fn command(&mut self, w: &Word) {
        self.close_addr();
        if w.chars.iter().all(|&c| is_expanded64(c)) {
            self.amd.push(w.chars_text());
            self.msg = Some(Msg::Amd);
            return;
        }
        self.msg = Some(match w.chars[0] {
            b'a' => {
                self.lqa = Some(Lqa::from_word(w));
                Msg::Skip
            }
            b'd' => {
                self.dtm.get_or_insert_with(String::new);
                Msg::Dtm
            }
            b'x' | b'y' | b'z' | b'{' => Msg::Skip, // CRC (A.5.6.1)
            _ => {
                let [a, b, c] = w.chars;
                self.cmds.push(format!("CMD {a:02x}{b:02x}{c:02x}"));
                Msg::Skip
            }
        });
    }

    fn finish(mut self) -> Call {
        self.close_addr();
        let from = best_address(&self.from);
        let amd: Vec<String> = self
            .amd
            .iter()
            .map(|t| t.trim_end().to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let kind = if !amd.is_empty() {
            Kind::Amd
        } else if self.lqa.is_some() {
            Kind::Lqa
        } else if !self.to.is_empty() {
            Kind::Call
        } else if !from.is_empty() && self.stray == 0 && self.cmds.is_empty() && self.dtm.is_none()
        {
            Kind::Sound
        } else {
            Kind::Other
        };
        let first = self.words.first().map_or(0, |w| w.end);
        let last = self.words.last().map_or(0, |w| w.end);
        let slots = ((last - first + WORD_SAMPLES / 2) / WORD_SAMPLES + 1) as u32;
        let received = self.words.len() as u32;
        let snr = self.words.iter().map(|w| w.snr_db).sum::<f32>() / received.max(1) as f32;
        Call {
            kind,
            start: first.saturating_sub(WORD_SAMPLES),
            end: last,
            from,
            twas: self.twas,
            to: self.to,
            amd,
            dtm: self.dtm.map(|t| t.trim_end().to_string()),
            lqa: self.lqa,
            cmds: self.cmds,
            words: self
                .words
                .iter()
                .take(MAX_WORDS)
                .map(|w| format!("{} {}", w.word.preamble.name(), printable(&w.word)))
                .collect(),
            received,
            corrected: self.words.iter().filter(|w| w.corrected > 0).count() as u32,
            lost: slots.saturating_sub(received),
            snr_db: snr,
        }
    }
}

/// A word's characters with the unprintable ones as `·`.
fn printable(w: &Word) -> String {
    w.chars
        .iter()
        .map(|&c| {
            if (0x20..0x7F).contains(&c) {
                c as char
            } else {
                '·'
            }
        })
        .collect()
}

/// The calls of one channel's word stream.
#[derive(Default)]
pub struct Calls {
    frame: Option<Frame>,
    out: Vec<Call>,
}

/// Missing words after which a frame is over.
const GAP_WORDS: u64 = 2;

impl Calls {
    pub fn new() -> Calls {
        Calls::default()
    }

    /// Take the receiver's words.
    pub fn push(&mut self, words: &[RxWord]) {
        for rx in words {
            let late = self
                .frame
                .as_ref()
                .and_then(|f| f.words.last())
                .is_some_and(|l| {
                    rx.end > l.end + (GAP_WORDS + 1) * WORD_SAMPLES + WORD_SAMPLES / 2
                });
            if late {
                self.close();
            }
            let f = self.frame.get_or_insert_with(Frame::default);
            if !f.take(rx) {
                self.close();
                let mut f = Frame::default();
                f.take(rx);
                self.frame = Some(f);
            }
        }
    }

    /// The receiver has reached sample `now`: close a frame gone quiet.
    pub fn tick(&mut self, now: u64) {
        let quiet = self
            .frame
            .as_ref()
            .and_then(|f| f.words.last())
            .is_some_and(|l| now > l.end + (GAP_WORDS + 1) * WORD_SAMPLES + WORD_SAMPLES / 2);
        if quiet {
            self.close();
        }
    }

    /// The kind of the frame being heard, as far as it goes; None when the
    /// channel is quiet.
    pub fn busy(&self) -> Option<Kind> {
        self.frame
            .as_ref()
            .filter(|f| !f.words.is_empty())
            .map(|f| f.clone().finish().kind)
    }

    /// Close the frame now (the end of a file, the channel left).
    pub fn close(&mut self) {
        if let Some(f) = self.frame.take()
            && !f.words.is_empty()
        {
            self.out.push(f.finish());
        }
    }

    /// The calls closed since the last call.
    pub fn take(&mut self) -> Vec<Call> {
        std::mem::take(&mut self.out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ale::tx;
    use crate::ale::word::Word;

    /// Words as the receiver gives them, one slot apart from `at`.
    fn rx(words: &[Word], at: u64) -> Vec<RxWord> {
        words
            .iter()
            .enumerate()
            .map(|(i, &word)| RxWord {
                word,
                end: at + (i as u64 + 1) * WORD_SAMPLES,
                unanimous: 48,
                corrected: 0,
                snr_db: 20.0,
            })
            .collect()
    }

    fn calls(words: &[RxWord]) -> Vec<Call> {
        let mut c = Calls::new();
        c.push(words);
        c.close();
        c.take()
    }

    #[test]
    fn a_sounding_is_one_call_from_its_whole_address() {
        let mut w = rx(&tx::sounding("SL3ZXB", true, 6), 0);
        w.remove(5); // a lost DATA word leaves `SL3` once
        let c = calls(&w);
        assert_eq!(c.len(), 1);
        assert_eq!(
            (c[0].kind, c[0].from.as_str(), c[0].twas),
            (Kind::Sound, "SL3ZXB", true)
        );
        assert_eq!((c[0].received, c[0].lost), (11, 1));
        assert_eq!(c[0].words[0], "TWAS SL3");
    }

    #[test]
    fn a_call_keeps_the_whole_called_address_once() {
        let c = calls(&rx(&tx::call("OH2ABC", "SM5XYZ", 4, None), 1000));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].kind, Kind::Call);
        assert_eq!(c[0].to, ["OH2ABC"]);
        assert_eq!((c[0].from.as_str(), c[0].twas), ("SM5XYZ", false));
    }

    #[test]
    fn amd_text_is_read_and_unstuffed() {
        let c = calls(&rx(&tx::call("ABC", "XYZ1", 2, Some("QSL? 73 DE XYZ1")), 0));
        assert_eq!(c[0].kind, Kind::Amd);
        assert_eq!(c[0].amd, ["QSL? 73 DE XYZ1"]);
        assert_eq!(
            (c[0].to.clone(), c[0].from.as_str()),
            (vec!["ABC".to_string()], "XYZ1")
        );
    }

    #[test]
    fn the_answer_is_a_call_of_its_own() {
        let mut w = rx(&tx::call("ABC", "XYZ", 2, None), 0);
        let at = w.last().unwrap().end;
        w.extend(rx(&tx::call("XYZ", "ABC", 0, None), at));
        let c = calls(&w);
        assert_eq!(c.len(), 2);
        assert_eq!((c[1].to[0].as_str(), c[1].from.as_str()), ("XYZ", "ABC"));
    }

    #[test]
    fn a_gap_of_three_words_ends_a_frame() {
        let mut w = rx(&tx::sounding("HFL", true, 2), 0);
        let at = w.last().unwrap().end + 3 * WORD_SAMPLES;
        w.extend(rx(&tx::sounding("ICZ", true, 2), at));
        let c = calls(&w);
        assert_eq!(
            c.iter().map(|c| c.from.as_str()).collect::<Vec<_>>(),
            ["HFL", "ICZ"]
        );
        // A quiet channel closes the open frame on a tick.
        let mut cs = Calls::new();
        let w = rx(&tx::sounding("PLA", true, 2), 0);
        cs.push(&w);
        cs.tick(w[1].end + 2 * WORD_SAMPLES);
        assert!(cs.take().is_empty());
        cs.tick(w[1].end + 4 * WORD_SAMPLES);
        assert_eq!(cs.take()[0].from, "PLA");
    }

    #[test]
    fn group_calls_list_each_address() {
        use Preamble::*;
        let words = [
            Word::text(Thru, "ABC", b'@'),
            Word::text(Rep, "DEF", b'@'),
            Word::text(To, "ABC", b'@'),
            Word::text(Data, "1@@", b'@'),
            Word::text(Rep, "DEF", b'@'),
            Word::text(Tis, "XYZ", b'@'),
        ];
        let c = calls(&rx(&words, 0));
        assert_eq!(c[0].to, ["ABC1", "DEF"]);
        assert_eq!(c[0].kind, Kind::Call);
    }

    #[test]
    fn lqa_values_come_from_the_cmd_word() {
        // W11 reply = 1, MP 2, SINAD 17, BER 3.
        let mut w = Word::new(Preamble::Cmd, [b'a', 0, 0]);
        let bits = w.bits() | 1 << 13 | 2 << 10 | 17 << 5 | 3;
        w = Word::from_bits(bits);
        let l = Lqa::from_word(&w);
        assert_eq!(
            l,
            Lqa {
                reply: true,
                mp: Some(2),
                sinad: Some(17),
                ber: Some(3)
            }
        );
        assert_eq!(l.ber_rate(), Some(0.02129));
        let none = Lqa::from_word(&Word::from_bits(
            Word::new(Preamble::Cmd, [b'a', 0, 0]).bits() | 0x1FFF,
        ));
        assert_eq!((none.mp, none.sinad, none.ber), (None, None, None));
        let mut words = tx::call("ABC", "XYZ", 0, None);
        words.insert(1, w);
        let c = calls(&rx(&words, 0));
        assert_eq!((c[0].kind, c[0].lqa), (Kind::Lqa, Some(l)));
    }

    #[test]
    fn dtm_text_and_crc_words_are_kept_apart() {
        use Preamble::*;
        let words = [
            Word::text(To, "USM", b'@'),
            Word::new(Cmd, *b"dwy"),
            Word::text(Data, "WE ", b'@'),
            Word::text(Rep, "SAW", b'@'),
            Word::new(Cmd, [b'x', 0x0b, b'P']),
            Word::text(Tis, "SHA", b'@'),
        ];
        let c = calls(&rx(&words, 0));
        assert_eq!(c[0].dtm.as_deref(), Some("WE SAW"));
        assert!(c[0].cmds.is_empty());
        assert_eq!(c[0].words[4], "CMD x·P");
    }

    #[test]
    fn stray_words_make_other() {
        let c = calls(&rx(&[Word::text(Preamble::Data, "ABC", b'@')], 0));
        assert_eq!(c[0].kind, Kind::Other);
        // A frame caught after its start: message words, then the end.
        let words = [
            Word::text(Preamble::Data, "ION", b'@'),
            Word::text(Preamble::Rep, " AL", b'@'),
            Word::text(Preamble::Tis, "SHA", b'@'),
        ];
        let c = calls(&rx(&words, 0));
        assert_eq!((c[0].kind, c[0].from.as_str()), (Kind::Other, "SHA"));
    }

    #[test]
    fn the_recordings_make_their_soundings() {
        use crate::ale::modem::Modem;
        for (file, from) in [
            ("ale_11226_PLA_20261208T111909Z.wav", "PLA"),
            ("ale_14109_SL3ZXB_20261208T110430Z.wav", "SL3ZXB"),
        ] {
            let path = format!("{}/tests/data/ale/{file}", env!("CARGO_MANIFEST_DIR"));
            let mut r = crate::dsc::wav::WavReader::open(std::path::Path::new(&path)).unwrap();
            let x: Vec<f32> = r
                .read_all()
                .unwrap()
                .iter()
                .map(|&v| f32::from(v) / 32768.0)
                .collect();
            let mut m = Modem::new();
            m.process_real(&x);
            m.flush();
            let mut c = Calls::new();
            c.push(&m.take());
            c.tick(m.samples());
            let got = c.take();
            assert_eq!(got.len(), 1, "{file}: {got:?}");
            assert_eq!(
                (got[0].kind, got[0].from.as_str(), got[0].lost),
                (Kind::Sound, from, 0)
            );
        }
    }
}
