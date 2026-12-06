//! ITA2 / Baudot (US figures, as fldigi's `rtty.cxx`): the 5-bit code with
//! its letters and figures shifts, receive and transmit (the transmit side
//! only for tests).

/// The letters shift.
pub const LTRS: u8 = 0x1F;
/// The figures shift.
pub const FIGS: u8 = 0x1B;
/// The space (unshift-on-space returns to letters).
pub const SPACE: u8 = 0x04;
pub const CR: u8 = 0x08;
pub const LF: u8 = 0x02;

const LETTERS: [char; 32] = [
    '\0', 'E', '\n', 'A', ' ', 'S', 'I', 'U', '\r', 'D', 'R', 'J', 'N', 'F', 'C', 'K', 'T', 'Z',
    'L', 'W', 'H', 'Y', 'P', 'Q', 'O', 'B', 'G', ' ', 'M', 'X', 'V', ' ',
];

/// The US figures case (the bell, 5, shows as nothing).
const FIGURES: [char; 32] = [
    '\0', '3', '\n', '-', ' ', '\x07', '8', '7', '\r', '$', '4', '\'', ',', '!', ':', '(', '5',
    '"', ')', '2', '#', '6', '0', '1', '9', '?', '&', ' ', '.', '/', ';', ' ',
];

/// The receive side: the shift state.
#[derive(Debug, Clone, Default)]
pub struct Decoder {
    figures: bool,
    /// Unshift on space: a space returns to letters.
    pub uos: bool,
}

impl Decoder {
    pub fn new(uos: bool) -> Self {
        Self {
            figures: false,
            uos,
        }
    }

    /// The character of `code` (None for a shift or the null code).
    pub fn decode(&mut self, code: u8) -> Option<char> {
        match code & 0x1F {
            LTRS => {
                self.figures = false;
                None
            }
            FIGS => {
                self.figures = true;
                None
            }
            SPACE => {
                if self.uos {
                    self.figures = false;
                }
                Some(' ')
            }
            c => {
                let ch = if self.figures {
                    FIGURES[c as usize]
                } else {
                    LETTERS[c as usize]
                };
                (ch != '\0' && ch != '\x07').then_some(ch)
            }
        }
    }

    pub fn reset(&mut self) {
        self.figures = false;
    }
}

/// The codes for `text` with the shifts it needs, starting in letters
/// (tests and the synthesizer). After a space the next character's shift
/// is sent again, so the text reads the same with unshift-on-space on or
/// off.
pub fn encode(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    // None: not known (after a space)
    let mut figures = Some(false);
    for ch in text.chars() {
        let ch = ch.to_ascii_uppercase();
        if ch == ' ' {
            out.push(SPACE);
            figures = None;
            continue;
        }
        if ch == '\n' {
            out.extend([CR, LF]);
            continue;
        }
        if let Some(i) = LETTERS.iter().position(|&c| c == ch).filter(|&i| i != 0) {
            if figures != Some(false) {
                out.push(LTRS);
                figures = Some(false);
            }
            out.push(i as u8);
        } else if let Some(i) = FIGURES.iter().position(|&c| c == ch).filter(|&i| i != 0) {
            if figures != Some(true) {
                out.push(FIGS);
                figures = Some(true);
            }
            out.push(i as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_through_the_shifts() {
        for uos in [true, false] {
            let mut d = Decoder::new(uos);
            let s: String = encode("DDH7 50/450 1234 WIND 270/15KT\n")
                .into_iter()
                .filter_map(|c| d.decode(c))
                .collect();
            assert_eq!(s, "DDH7 50/450 1234 WIND 270/15KT\r\n");
        }
    }

    #[test]
    fn unshift_on_space_returns_to_letters_only_when_on() {
        let codes = [FIGS, 1, SPACE, 1];
        let run = |uos| {
            let mut d = Decoder::new(uos);
            codes
                .iter()
                .filter_map(|&c| d.decode(c))
                .collect::<String>()
        };
        assert_eq!(run(true), "3 E");
        assert_eq!(run(false), "3 3");
    }
}
