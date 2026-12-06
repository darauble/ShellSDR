//! Reading the schedule's lines: the frequency-sorted text (`freq-Xzz.txt`,
//! fixed columns) and the CSV database (`sked-Xzz.csv`, semicolons).

/// One schedule line, as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Row<'a> {
    pub khz: f64,
    /// `HHMM` start and end, UTC (`end` may be below `start`: past
    /// midnight; `0000-2400` all day).
    pub start: u16,
    pub end: u16,
    pub days: &'a str,
    pub itu: &'a str,
    pub station: &'a str,
    pub lang: &'a str,
    pub target: &'a str,
    /// The transmitter site: `k`, `/BEN-p`, `/KWT` or empty.
    pub site: &'a str,
}

/// The header's season (`B26`) and validity (`October 25, 2026 - March
/// 28, 2027`), and the validity's last day.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Header {
    pub season: String,
    pub valid: String,
    /// (year, month, day) of the validity's end.
    pub valid_until: Option<(i32, u32, u32)>,
}

/// The lines of a schedule, text or CSV (by content), with lines that could
/// not be read counted.
pub fn rows(text: &str) -> (Header, Vec<Row<'_>>, usize) {
    let csv = text
        .lines()
        .next()
        .is_some_and(|l| l.trim_start_matches('\u{feff}').starts_with("kHz;"));
    if csv { csv_rows(text) } else { text_rows(text) }
}

fn time(s: &str) -> Option<(u16, u16)> {
    let (a, b) = s.trim().split_once('-')?;
    let num = |t: &str| -> Option<u16> {
        (t.len() == 4 && t.bytes().all(|c| c.is_ascii_digit()))
            .then(|| t.parse().ok())
            .flatten()
    };
    let (a, b) = (num(a)?, num(b)?);
    let ok = |v: u16| v <= 2400 && v % 100 < 60;
    (ok(a) && ok(b)).then_some((a, b))
}

fn col(line: &str, from: usize, to: usize) -> &str {
    let to = to.min(line.len());
    if from >= to {
        return "";
    }
    line.get(from..to).unwrap_or("").trim()
}

fn text_rows(text: &str) -> (Header, Vec<Row<'_>>, usize) {
    let mut header = Header::default();
    let mut out = Vec::new();
    let mut bad = 0;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if !line.starts_with(|c: char| c.is_ascii_digit()) {
            header_line(line, &mut header);
            continue;
        }
        // char boundaries: a non-ASCII name (Latin-1 decoded) shifts
        // nothing, as each Latin-1 byte became one char; columns are
        // counted in chars.
        let row = if line.is_ascii() {
            text_row(line)
        } else {
            None
        };
        match row.or_else(|| text_row_chars(line)) {
            Some(r) => out.push(r),
            None => bad += 1,
        }
    }
    (header, out, bad)
}

fn text_row(line: &str) -> Option<Row<'_>> {
    let khz: f64 = col(line, 0, 14).parse().ok()?;
    let (start, end) = time(col(line, 14, 23))?;
    Some(Row {
        khz,
        start,
        end,
        days: col(line, 24, 30),
        itu: col(line, 30, 34),
        station: col(line, 34, 58),
        lang: col(line, 58, 62),
        target: col(line, 62, 71),
        site: col(line, 71, line.len()),
    })
}

/// As [`text_row`], the columns counted in characters.
fn text_row_chars(line: &str) -> Option<Row<'_>> {
    let at = |c: usize| line.char_indices().nth(c).map_or(line.len(), |(i, _)| i);
    let cut = |a: usize, b: usize| line.get(at(a)..at(b)).unwrap_or("").trim();
    let khz: f64 = cut(0, 14).parse().ok()?;
    let (start, end) = time(cut(14, 23))?;
    Some(Row {
        khz,
        start,
        end,
        days: cut(24, 30),
        itu: cut(30, 34),
        station: cut(34, 58),
        lang: cut(58, 62),
        target: cut(62, 71),
        site: line.get(at(71)..).unwrap_or("").trim(),
    })
}

fn header_line(line: &str, h: &mut Header) {
    let t = line.trim();
    if h.season.is_empty()
        && let Some(rest) = t.strip_prefix("BC ")
    {
        h.season = rest.split_whitespace().next().unwrap_or("").to_string();
    }
    if let Some(v) = t.strip_prefix("Valid ") {
        h.valid = v.to_string();
        h.valid_until = v.rsplit_once(" - ").and_then(|(_, end)| us_date(end));
    }
}

/// `March 28, 2027`.
fn us_date(s: &str) -> Option<(i32, u32, u32)> {
    const MONTHS: [&str; 12] = [
        "january",
        "february",
        "march",
        "april",
        "may",
        "june",
        "july",
        "august",
        "september",
        "october",
        "november",
        "december",
    ];
    let mut w = s.split([' ', ',']).filter(|w| !w.is_empty());
    let month = w.next()?.to_ascii_lowercase();
    let m = MONTHS.iter().position(|n| *n == month)? as u32 + 1;
    let d: u32 = w.next()?.parse().ok()?;
    let y: i32 = w.next()?.parse().ok()?;
    Some((y, m, d))
}

fn csv_rows(text: &str) -> (Header, Vec<Row<'_>>, usize) {
    let mut out = Vec::new();
    let mut bad = 0;
    for line in text.lines().skip(1) {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split(';').collect();
        let get = |i: usize| f.get(i).map_or("", |s| s.trim());
        // persistence 8: an inactive entry
        if get(8) == "8" {
            continue;
        }
        let row = (|| {
            Some(Row {
                khz: get(0).parse().ok()?,
                start: time(get(1))?.0,
                end: time(get(1))?.1,
                days: get(2),
                itu: get(3),
                station: get(4),
                lang: get(5),
                target: get(6),
                site: get(7),
            })
        })();
        match row {
            Some(r) => out.push(r),
            None => bad += 1,
        }
    }
    (Header::default(), out, bad)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const SAMPLE: &str = "BC B26 - The comprehensive shortwave broadcasting schedule
==========================================================
                  FREQUENCY VERSION
         Valid October 25, 2026 - March 28, 2027

kHz           Time(UTC) Days  ITU Station                Lang. Target   Remarks
================================================================================

18.1          0000-2400       RUS RDL Russian Navy         -CW RUS         xx
765           1620-0120       IRN IRIB Voice of I.R.Iran   A   ME          c
1566          1955-2010 Mo    SWZ Trans World Radio        DEN WAf         /BEN-p
4955          1000-1400       PRU R.Cultura Amauta, Huanta S,Q PRU         hu
";

    #[test]
    fn the_text_columns_and_the_header() {
        let (h, r, bad) = rows(SAMPLE);
        assert_eq!(bad, 0);
        assert_eq!(h.season, "B26");
        assert_eq!(h.valid_until, Some((2027, 3, 28)));
        assert_eq!(r.len(), 4);
        assert_eq!(r[0].khz, 18.1);
        assert_eq!((r[0].start, r[0].end), (0, 2400));
        assert_eq!(r[0].lang, "-CW");
        assert_eq!(r[1].station, "IRIB Voice of I.R.Iran");
        assert_eq!((r[1].start, r[1].end), (1620, 120));
        assert_eq!(r[2].days, "Mo");
        assert_eq!(r[2].site, "/BEN-p");
        assert_eq!(r[3].station, "R.Cultura Amauta, Huanta");
        assert_eq!(r[3].lang, "S,Q");
        assert_eq!(r[3].target, "PRU");
    }

    #[test]
    fn a_latin1_name_keeps_the_columns() {
        let line = "873           0500-0600       HNG Nemzetiségi Rádió        D   HNG         lh";
        let (_, r, bad) = rows(line);
        assert_eq!(bad, 0);
        assert_eq!(r[0].station, "Nemzetiségi Rádió");
        assert_eq!(r[0].lang, "D");
        assert_eq!(r[0].site, "lh");
    }

    #[test]
    fn the_csv_database() {
        let csv = "kHz;Time(UTC);Days;ITU;Station;Lng;Target;Remarks;P;Start;Stop\n\
                   765;1620-0120;;IRN;IRIB Voice of I.R.Iran;A;ME;c;1;;\n\
                   999;0000-0100;;XXX;Gone;E;Eu;;8;;\n\
                   bad;line\n";
        let (_, r, bad) = rows(csv);
        assert_eq!(r.len(), 1);
        assert_eq!(bad, 1);
        assert_eq!(r[0].station, "IRIB Voice of I.R.Iran");
        assert_eq!(r[0].site, "c");
    }
}
