//! Baud / shift pairs (0.4.29): the common ones built in, the user's own
//! kept in the profile (`Config::rtty_pairs`) and held here for the
//! settings schema, which has no other way to reach the profile.

use std::sync::RwLock;

/// One RTTY speed and shift.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    pub baud: f64,
    pub shift: f64,
}

/// The lowest and highest speed and shift a pair may have.
pub const BAUD_RANGE: (f64, f64) = (10.0, 300.0);
pub const SHIFT_RANGE: (f64, f64) = (20.0, 1500.0);

/// Built in: amateur 45.45/170, the weather and press services (DWD
/// 50/450), the 850 Hz nets.
pub const BUILTIN: [Pair; 8] = [
    Pair::new(45.45, 170.0),
    Pair::new(50.0, 85.0),
    Pair::new(50.0, 170.0),
    Pair::new(50.0, 450.0),
    Pair::new(50.0, 850.0),
    Pair::new(75.0, 170.0),
    Pair::new(75.0, 850.0),
    Pair::new(100.0, 850.0),
];

/// The default pair (DWD).
pub const DEFAULT: Pair = Pair::new(50.0, 450.0);

static USER: RwLock<Vec<Pair>> = RwLock::new(Vec::new());

fn num(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

impl Pair {
    pub const fn new(baud: f64, shift: f64) -> Self {
        Self { baud, shift }
    }

    /// `50/450`, `45.45/170`.
    pub fn name(&self) -> String {
        format!("{}/{}", num(self.baud), num(self.shift))
    }

    /// From `baud/shift` (spaces allowed), within the ranges.
    pub fn parse(s: &str) -> Option<Self> {
        let (b, sh) = s.split_once('/')?;
        let baud: f64 = b.trim().parse().ok()?;
        let shift: f64 = sh.trim().trim_end_matches("Hz").trim().parse().ok()?;
        let ok = |x: f64, r: (f64, f64)| x.is_finite() && x >= r.0 && x <= r.1;
        (ok(baud, BAUD_RANGE) && ok(shift, SHIFT_RANGE)).then(|| Self::new(baud, shift))
    }

    fn same(&self, o: &Pair) -> bool {
        self.name() == o.name()
    }

    pub fn is_builtin(&self) -> bool {
        BUILTIN.iter().any(|b| b.same(self))
    }
}

/// The user's pairs.
pub fn user() -> Vec<Pair> {
    USER.read().map(|u| u.clone()).unwrap_or_default()
}

/// Replace the user's pairs (from the profile): duplicates of a built-in
/// pair or of each other and unreadable entries are dropped.
pub fn set_user_names(names: &[String]) {
    let mut out: Vec<Pair> = Vec::new();
    for p in names.iter().filter_map(|n| Pair::parse(n)) {
        if !p.is_builtin() && !out.iter().any(|o| o.same(&p)) {
            out.push(p);
        }
    }
    if let Ok(mut u) = USER.write() {
        *u = out;
    }
}

/// The user's pairs as the profile keeps them.
pub fn user_names() -> Vec<String> {
    user().iter().map(Pair::name).collect()
}

/// Every pair in menu order: the built-in ones, then the user's.
pub fn all() -> Vec<Pair> {
    let mut v = BUILTIN.to_vec();
    v.extend(user());
    v
}

/// Add a pair of the user's; Err says why not.
pub fn add(p: Pair) -> Result<(), String> {
    if all().iter().any(|o| o.same(&p)) {
        return Err(format!("{} is already in the list", p.name()));
    }
    let mut u = USER.write().map_err(|_| "pairs locked".to_string())?;
    u.push(p);
    Ok(())
}

/// Remove a pair of the user's; a built-in one stays.
pub fn remove(p: Pair) -> Result<(), String> {
    if p.is_builtin() {
        return Err(format!("{} is built in", p.name()));
    }
    let mut u = USER.write().map_err(|_| "pairs locked".to_string())?;
    let before = u.len();
    u.retain(|o| !o.same(&p));
    if u.len() == before {
        return Err(format!("{} is not in the list", p.name()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_parse_and_print() {
        assert_eq!(Pair::new(45.45, 170.0).name(), "45.45/170");
        assert_eq!(Pair::parse(" 50 / 450 Hz"), Some(Pair::new(50.0, 450.0)));
        assert_eq!(Pair::parse("75/850"), Some(Pair::new(75.0, 850.0)));
        assert_eq!(Pair::parse("5/450"), None, "too slow");
        assert_eq!(Pair::parse("50"), None);
        assert_eq!(Pair::parse("50/x"), None);
    }

    #[test]
    fn the_users_pairs_come_after_the_built_in_ones() {
        // the only test touching the global list
        set_user_names(&[
            "50/450".into(),
            "200/1000".into(),
            "200/1000".into(),
            "x".into(),
        ]);
        assert_eq!(user_names(), vec!["200/1000"], "duplicates dropped");
        assert!(add(Pair::new(50.0, 450.0)).is_err(), "built in");
        add(Pair::new(150.0, 300.0)).unwrap();
        let all = all();
        assert_eq!(all.len(), BUILTIN.len() + 2);
        assert_eq!(all.last().unwrap().name(), "150/300");
        assert!(remove(Pair::new(50.0, 450.0)).is_err());
        remove(Pair::new(200.0, 1000.0)).unwrap();
        assert_eq!(user_names(), vec!["150/300"]);
        set_user_names(&[]);
    }
}
