//! Maidenhead locators: four or six characters to the middle of the
//! square (degrees), for the distance of a station or a balloon.

/// Whether `s` is a 4 or 6 character locator (`JO62`, `KO24ab`). `RR73`
/// is a locator by its shape but FT8's sign-off: the caller decides.
pub fn is_grid(s: &str) -> bool {
    let b = s.as_bytes();
    let field =
        |c: u8| c.to_ascii_uppercase().is_ascii_uppercase() && c.to_ascii_uppercase() <= b'R';
    let sub = |c: u8| c.to_ascii_uppercase().is_ascii_uppercase() && c.to_ascii_uppercase() <= b'X';
    (b.len() == 4 || b.len() == 6)
        && field(b[0])
        && field(b[1])
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && (b.len() == 4 || (sub(b[4]) && sub(b[5])))
}

/// The middle of the locator's square: (latitude, longitude).
pub fn to_lat_lon(s: &str) -> Option<(f64, f64)> {
    if !is_grid(s) {
        return None;
    }
    let b: Vec<u8> = s.bytes().map(|c| c.to_ascii_uppercase()).collect();
    let mut lon = f64::from(b[0] - b'A') * 20.0 - 180.0 + f64::from(b[2] - b'0') * 2.0;
    let mut lat = f64::from(b[1] - b'A') * 10.0 - 90.0 + f64::from(b[3] - b'0');
    if b.len() == 6 {
        lon += f64::from(b[4] - b'A') * (2.0 / 24.0) + 1.0 / 24.0;
        lat += f64::from(b[5] - b'A') * (1.0 / 24.0) + 0.5 / 24.0;
    } else {
        lon += 1.0;
        lat += 0.5;
    }
    Some((lat, lon))
}

/// The locator of a position, 4 or 6 characters.
pub fn from_lat_lon(lat: f64, lon: f64, len: usize) -> String {
    let lon = (lon + 180.0).clamp(0.0, 359.999_999);
    let lat = (lat + 90.0).clamp(0.0, 179.999_999);
    let mut s = String::new();
    s.push(char::from(b'A' + (lon / 20.0) as u8));
    s.push(char::from(b'A' + (lat / 10.0) as u8));
    s.push(char::from(b'0' + ((lon % 20.0) / 2.0) as u8));
    s.push(char::from(b'0' + (lat % 10.0) as u8));
    if len >= 6 {
        s.push(char::from(b'a' + ((lon % 2.0) * 12.0) as u8));
        s.push(char::from(b'a' + ((lat % 1.0) * 24.0) as u8));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_position_has_its_locator() {
        assert_eq!(from_lat_lon(54.69, 25.28, 6), "KO24pq");
        assert_eq!(from_lat_lon(-33.9, 151.2, 4), "QF56");
        let (la, lo) = to_lat_lon("KO24pq").unwrap();
        assert_eq!(from_lat_lon(la, lo, 6), "KO24pq");
    }

    #[test]
    fn locators_are_recognised() {
        assert!(is_grid("JO62"));
        assert!(is_grid("ko24ab"));
        assert!(is_grid("RR73"), "by its shape");
        assert!(!is_grid("JS62"), "fields go to R");
        assert!(!is_grid("JO6"));
        assert!(!is_grid("JO62AZ"), "subsquares go to X");
        assert!(!is_grid("-12"));
    }

    #[test]
    fn a_locator_is_the_middle_of_its_square() {
        let (la, lo) = to_lat_lon("JO62").unwrap();
        assert!(
            (la - 52.5).abs() < 1e-9 && (lo - 13.0).abs() < 1e-9,
            "{la} {lo}"
        );
        // KO24ab: Vilnius area, 54.06 N 24.13 E
        let (la, lo) = to_lat_lon("KO24ab").unwrap();
        assert!((la - (54.0 + 1.5 / 24.0)).abs() < 1e-9, "{la}");
        assert!((lo - (24.0 + 1.0 / 24.0)).abs() < 1e-9, "{lo}");
        assert_eq!(to_lat_lon("XX99"), None);
    }
}
