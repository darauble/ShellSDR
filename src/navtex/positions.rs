//! Positions written in NAVTEX text (DSQrust 0.3.11; ShellSDR 0.4.44), for the map: the forms the
//! warnings use, degrees and minutes with a hemisphere letter.
//!
//! - `54-12.3N 012-34.5E`, `54-12N 012-34E` (the usual)
//! - `54 12.3N 012 34.5E`, `54 12.3 N 012 34.5 E`
//! - `5412.3N 01234.5E`, `5412N 01234E` (two and three degree digits)
//! - `54-12,3N 012-34,5E` (a decimal comma)
//!
//! A latitude must be followed by a longitude (a comma, `AND` or spaces
//! between them); minutes are under 60.

/// A latitude and longitude (degrees).
pub type LatLon = (f64, f64);

/// One coordinate read at `i` in `b`: (degrees, minutes, letter, end).
fn coord(
    b: &[u8],
    i: usize,
    deg_digits: usize,
    letters: &[u8; 2],
) -> Option<(f64, f64, u8, usize)> {
    let digits = |from: usize| b[from..].iter().take_while(|c| c.is_ascii_digit()).count();
    if i > 0 && (b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'.') {
        return None;
    }
    let n = digits(i);
    let (deg, mut j) = if n == deg_digits + 2 {
        // compact: degrees and minutes run together
        (
            std::str::from_utf8(&b[i..i + deg_digits])
                .ok()?
                .parse::<f64>()
                .ok()?,
            i + deg_digits,
        )
    } else if (1..=deg_digits).contains(&n) && matches!(b.get(i + n), Some(b'-' | b' ')) {
        (
            std::str::from_utf8(&b[i..i + n])
                .ok()?
                .parse::<f64>()
                .ok()?,
            i + n + 1,
        )
    } else {
        return None;
    };
    let m = digits(j);
    if !(1..=2).contains(&m) {
        return None;
    }
    let mut min_text = String::from_utf8_lossy(&b[j..j + m]).into_owned();
    j += m;
    if matches!(b.get(j), Some(b'.' | b',')) && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
        let f = digits(j + 1);
        min_text.push('.');
        min_text.push_str(&String::from_utf8_lossy(&b[j + 1..j + 1 + f]));
        j += 1 + f;
    }
    let min: f64 = min_text.parse().ok()?;
    if min >= 60.0 {
        return None;
    }
    if b.get(j) == Some(&b' ') {
        j += 1;
    }
    let l = *b.get(j)?;
    if !letters.contains(&l) || b.get(j + 1).is_some_and(u8::is_ascii_alphanumeric) {
        return None;
    }
    Some((deg, min, l, j + 1))
}

/// The positions in `text`, in order, each once.
pub fn positions(text: &str) -> Vec<LatLon> {
    let up = text.to_ascii_uppercase();
    let b = up.as_bytes();
    let mut out: Vec<LatLon> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let Some((ld, lm, ns, end)) = coord(b, i, 2, b"NS") else {
            i += 1;
            continue;
        };
        // the longitude after spaces, a comma or AND
        let mut j = end;
        loop {
            match b.get(j) {
                Some(b' ' | b',' | b'/') => j += 1,
                Some(b'A') if up[j..].starts_with("AND ") => j += 4,
                _ => break,
            }
        }
        let Some((od, om, ew, end2)) = coord(b, j, 3, b"EW") else {
            i = end;
            continue;
        };
        let lat = (ld + lm / 60.0) * if ns == b'S' { -1.0 } else { 1.0 };
        let lon = (od + om / 60.0) * if ew == b'W' { -1.0 } else { 1.0 };
        if lat.abs() <= 90.0 && lon.abs() <= 180.0 {
            let p = ((lat * 1e6).round() / 1e6, (lon * 1e6).round() / 1e6);
            if !out.contains(&p) {
                out.push(p);
            }
        }
        i = end2;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: LatLon, b: LatLon) -> bool {
        (a.0 - b.0).abs() < 1e-4 && (a.1 - b.1).abs() < 1e-4
    }

    #[test]
    fn the_usual_forms_are_read() {
        let t = "BALTIC NAV WARNING 123\nWRECK IN 54-12.3N 012-34.5E.\nBUOY 5412N 01234E AND 54 30.0 N 013 00.0 E\nAREA 55-00,5N 015-30,5W";
        let p = positions(t);
        assert_eq!(p.len(), 4, "{p:?}");
        assert!(near(p[0], (54.205, 12.575)));
        assert!(near(p[1], (54.2, 12.566_667)));
        assert!(near(p[2], (54.5, 13.0)));
        assert!(near(p[3], (55.008_333, -15.508_333)));
    }

    #[test]
    fn a_list_of_corners_and_the_southern_and_western_hemispheres() {
        let p = positions("AREA BOUNDED BY 33-10S 071-40W, 33-20S 071-50W, 33-10S 071-40W");
        assert_eq!(p.len(), 2, "each once: {p:?}");
        assert!(near(p[0], (-33.166_667, -71.666_667)));
    }

    #[test]
    fn numbers_that_are_not_positions_are_left_alone() {
        for t in [
            "NAVAREA I 123/26",
            "TIME 1200 UTC 30 NOV",
            "54-70N 012-34E",
            "FREQ 518 KHZ 4209.5",
            "54-12N",
            "ABC12-30N 012-00E",
            "WIND 10N 20E",
        ] {
            assert!(positions(t).is_empty(), "{t}: {:?}", positions(t));
        }
    }
}
