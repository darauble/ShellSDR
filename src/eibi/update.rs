//! `[Update]` (spec 54.7): the current season's `freq-Xzz.txt` and
//! `README.TXT` from eibispace.de, only when the user asks.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// Where EiBi keeps its files.
pub const BASE_URL: &str = "http://www.eibispace.de/dx/";

/// Days since 1970-01-01 of a civil date.
fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The day of the month of the last Sunday of `m` (31-day months: March,
/// October).
fn last_sunday(y: i32, m: u32) -> u32 {
    let last = days_from_civil(y, m, 31);
    // 1970-01-01 was a Thursday (4, Sunday = 0)
    let weekday = (last + 4).rem_euclid(7) as u32;
    31 - weekday
}

/// The season on `date` (year, month, day): A from the last Sunday of
/// March, B from the last Sunday of October (until March next year).
pub fn season(date: (i32, u32, u32)) -> String {
    let (y, m, d) = date;
    let a = (y, 3, last_sunday(y, 3));
    let b = (y, 10, last_sunday(y, 10));
    let (letter, year) = if date >= b {
        ('B', y)
    } else if date >= a {
        ('A', y)
    } else {
        ('B', y - 1)
    };
    let _ = (m, d);
    format!("{letter}{:02}", year.rem_euclid(100))
}

/// The schedule's file name for a season (`freq-b26.txt`).
pub fn file_name(season: &str) -> String {
    format!("freq-{}.txt", season.to_ascii_lowercase())
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(60)))
        .user_agent("shellsdr")
        .build()
        .into();
    let mut resp = agent.get(url).call().map_err(|e| format!("{url}: {e}"))?;
    resp.body_mut()
        .with_config()
        .limit(8 << 20)
        .read_to_vec()
        .map_err(|e| format!("{url}: {e}"))
}

/// What `[Update]` brought: the schedule's path, and why the README was
/// not updated when it was not (the schedule is used all the same).
#[derive(Debug, Clone, PartialEq)]
pub struct Downloaded {
    pub path: PathBuf,
    pub readme_error: Option<String>,
}

/// Download the season of `date` into `dir`: the schedule, then the README.
/// A file is replaced only when the new one reads (the schedule with
/// lines in it, the README with codes). A README that fails does not undo
/// the schedule. Blocks; call it on a thread.
pub fn download(dir: &Path, date: (i32, u32, u32)) -> Result<Downloaded, String> {
    download_with(dir, date, get)
}

fn download_with(
    dir: &Path,
    date: (i32, u32, u32),
    get: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<Downloaded, String> {
    let name = file_name(&season(date));
    let body = get(&format!("{BASE_URL}{name}"))?;
    let parsed = super::Schedule::parse(&super::decode(&body));
    if parsed.lines < 100 {
        return Err(format!("{name}: not a schedule ({} lines)", parsed.lines));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let path = dir.join(&name);
    write_via_temp(&path, &body)?;
    let readme_error = save_readme(&path, dir, &get).err();
    Ok(Downloaded { path, readme_error })
}

/// The README next to `schedule` (its existing name in any case, else
/// `README.TXT`), replaced only by one with codes in it.
fn save_readme(
    schedule: &Path,
    dir: &Path,
    get: &impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    let readme = get(&format!("{BASE_URL}README.TXT"))?;
    if super::Readme::parse(&super::decode(&readme))
        .countries
        .is_empty()
    {
        return Err("README.TXT: no codes in it".into());
    }
    let path = super::readme::find_next_to(schedule).unwrap_or_else(|| dir.join("README.TXT"));
    write_via_temp(&path, &readme)
}

fn write_via_temp(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seasons_change_on_the_last_sundays() {
        // 2026: 29 March and 25 October
        assert_eq!(last_sunday(2026, 3), 29);
        assert_eq!(last_sunday(2026, 10), 25);
        assert_eq!(season((2026, 12, 4)), "B26");
        assert_eq!(season((2026, 10, 24)), "A26");
        assert_eq!(season((2026, 10, 25)), "B26");
        assert_eq!(season((2027, 3, 27)), "B26");
        assert_eq!(season((2027, 3, 28)), "A27");
        assert_eq!(file_name("B26"), "freq-b26.txt");
    }

    #[test]
    fn a_failed_readme_keeps_the_new_schedule_and_the_old_readme() {
        let dir = std::env::temp_dir().join(format!("shellsdr-eibi-dl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("ReadMe.txt"), "old").unwrap();
        let line = "765           0000-0900       CHN CNR5 Cross-Strait Radio  M   TWN         f\n";
        let schedule = line.repeat(120);
        let fake = |readme: Result<&'static str, &'static str>| {
            let schedule = schedule.clone();
            move |url: &str| -> Result<Vec<u8>, String> {
                if url.ends_with("README.TXT") {
                    readme.map(|r| r.as_bytes().to_vec()).map_err(String::from)
                } else {
                    Ok(schedule.clone().into_bytes())
                }
            }
        };
        let d = download_with(&dir, (2027, 4, 1), fake(Err("timed out"))).unwrap();
        assert!(d.path.ends_with("freq-a27.txt"));
        assert!(d.path.is_file());
        assert_eq!(d.readme_error.as_deref(), Some("timed out"));
        assert_eq!(
            std::fs::read_to_string(dir.join("ReadMe.txt")).unwrap(),
            "old"
        );
        // a README without codes is not saved either
        let d = download_with(&dir, (2027, 4, 1), fake(Ok("<html>moved</html>"))).unwrap();
        assert!(d.readme_error.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.join("ReadMe.txt")).unwrap(),
            "old"
        );
        // a good one replaces it under its own name
        let good = "   II) Country codes.\n   LTU  Lithuania\n";
        let d = download_with(&dir, (2027, 4, 1), fake(Ok(good))).unwrap();
        assert_eq!(d.readme_error, None);
        assert_eq!(
            std::fs::read_to_string(dir.join("ReadMe.txt")).unwrap(),
            good
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
