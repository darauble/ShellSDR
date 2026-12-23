//! What an FT8 or FT4 text says (spec 71.6): who calls whom, a locator, a
//! report, a CQ. The decoder gives the text as WSJT-X prints it; free text,
//! telemetry and the other kinds parse to nothing.

use super::grid;

/// The parts of a standard message.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parsed {
    /// The sender (`DL1ABC`; empty when unknown or hashed as `<...>`).
    pub call: String,
    /// Whom it is to (empty for a CQ).
    pub to: String,
    pub cq: bool,
    /// A CQ's direction or activity (`DX`, `POTA`, `EU`).
    pub cq_to: String,
    pub grid: String,
    /// `-12`, `R+05`, `RRR`, `RR73`, `73`.
    pub report: String,
}

fn bare(c: &str) -> String {
    let c = c.trim_start_matches('<').trim_end_matches('>');
    if c == "..." {
        String::new()
    } else {
        c.to_string()
    }
}

fn is_call(s: &str) -> bool {
    let c = s.trim_start_matches('<').trim_end_matches('>');
    c == "..."
        || (c.len() >= 3
            && c.len() <= 13
            && c.chars().any(|x| x.is_ascii_digit())
            && c.chars().any(|x| x.is_ascii_alphabetic())
            && c.chars().all(|x| x.is_ascii_alphanumeric() || x == '/'))
}

fn is_report(s: &str) -> bool {
    let r = s.strip_prefix('R').unwrap_or(s);
    matches!(s, "RRR" | "RR73" | "73")
        || ((r.starts_with('-') || r.starts_with('+'))
            && r.len() >= 2
            && r[1..].chars().all(|c| c.is_ascii_digit()))
}

/// Parse a decoded FT8 / FT4 text.
pub fn parse(text: &str) -> Parsed {
    let t: Vec<&str> = text.split_whitespace().collect();
    let mut p = Parsed::default();
    let rest: &[&str];
    if t.first() == Some(&"CQ") {
        p.cq = true;
        // CQ [DX|POTA|...] CALL [GRID]
        match t.len() {
            2 | 3 if is_call(t[1]) => rest = &t[1..],
            3 | 4
                if !is_call(t[1])
                    || t[1].len() <= 4 && !t[1].chars().any(|c| c.is_ascii_digit()) =>
            {
                p.cq_to = t[1].to_string();
                rest = &t[2..];
            }
            _ => return Parsed::default(),
        }
        if rest.is_empty() || !is_call(rest[0]) {
            return Parsed::default();
        }
        p.call = bare(rest[0]);
        if let Some(g) = rest.get(1) {
            if grid::is_grid(g) && *g != "RR73" {
                p.grid = g.to_string();
            } else {
                return Parsed::default();
            }
        }
        return p;
    }
    // TO FROM [GRID|REPORT]
    if !(2..=3).contains(&t.len()) || !is_call(t[0]) || !is_call(t[1]) {
        return Parsed::default();
    }
    p.to = bare(t[0]);
    p.call = bare(t[1]);
    if let Some(x) = t.get(2) {
        if is_report(x) {
            p.report = x.to_string();
        } else if grid::is_grid(x) {
            p.grid = x.to_string();
        } else {
            return Parsed::default();
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pc(t: &str) -> (String, String, String, String, bool) {
        let p = parse(t);
        (p.call, p.to, p.grid, p.report, p.cq)
    }

    #[test]
    fn calls_and_cqs() {
        let s = String::from;
        assert_eq!(
            pc("CQ DL1ABC JO62"),
            (s("DL1ABC"), s(""), s("JO62"), s(""), true)
        );
        assert_eq!(pc("CQ DL1ABC"), (s("DL1ABC"), s(""), s(""), s(""), true));
        let p = parse("CQ DX LY2BOS KO24");
        assert_eq!(
            (p.cq_to.as_str(), p.call.as_str(), p.grid.as_str()),
            ("DX", "LY2BOS", "KO24")
        );
        let p = parse("CQ POTA K1ABC FN42");
        assert_eq!((p.cq_to.as_str(), p.call.as_str()), ("POTA", "K1ABC"));
    }

    #[test]
    fn exchanges() {
        let s = String::from;
        assert_eq!(
            pc("OH2XYZ DL1ABC JO62"),
            (s("DL1ABC"), s("OH2XYZ"), s("JO62"), s(""), false)
        );
        assert_eq!(
            pc("OH2XYZ DL1ABC -12"),
            (s("DL1ABC"), s("OH2XYZ"), s(""), s("-12"), false)
        );
        assert_eq!(pc("OH2XYZ DL1ABC R+05").3, "R+05");
        assert_eq!(
            pc("OH2XYZ DL1ABC RR73").3,
            "RR73",
            "a sign-off, not a locator"
        );
        assert_eq!(pc("OH2XYZ DL1ABC 73").3, "73");
        assert_eq!(pc("OH2XYZ DL1ABC").0, "DL1ABC");
        assert_eq!(
            pc("<PJ4/K1ABC> DL1ABC -07"),
            (s("DL1ABC"), s("PJ4/K1ABC"), s(""), s("-07"), false)
        );
        assert_eq!(pc("DL1ABC <...> RR73").0, "", "a hash not yet heard");
    }

    #[test]
    fn other_texts_parse_to_nothing() {
        assert_eq!(parse("TNX BOB 73 GL"), Parsed::default());
        assert_eq!(parse("HELLO"), Parsed::default());
        assert_eq!(parse(""), Parsed::default());
    }
}
