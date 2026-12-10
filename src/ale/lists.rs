//! The networks and stations (spec 60.5): one file per network in
//! `<dir>/lists/`, the built-in seed written there on first use, the user's
//! own `own.json`, `[Update]` from the sources checked in step 1 (60.10),
//! and where a station is (its position, a grid locator, its network's hub,
//! or an amateur call sign's country).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::prefix;
use super::record::StationRef;

/// A channel of a network.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Channel {
    pub khz: f64,
    #[serde(default)]
    pub label: String,
}

/// A station of a network. An address may hold `#` for any digit (the
/// Utility World list's way of writing a series: `00#`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Station {
    pub address: String,
    #[serde(default)]
    pub who: String,
    #[serde(default)]
    pub place: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    /// A Maidenhead locator (`KO24`, `JO89UH`), for an amateur station.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grid: String,
    #[serde(default)]
    pub note: String,
}

/// A network's hub: the distance of a station of it without a position of
/// its own (`to Geneva, the network's hub`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Hub {
    pub place: String,
    pub lat: f64,
    pub lon: f64,
}

/// A network: one file in the folder.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Network {
    pub name: String,
    #[serde(default)]
    pub what: String,
    #[serde(default)]
    pub source: String,
    /// The source's date, or the day `[Update]` fetched it (YYYY-MM-DD).
    #[serde(default)]
    pub date: String,
    /// `usb` or `lsb`.
    #[serde(default = "usb")]
    pub sideband: String,
    #[serde(default)]
    pub note: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<Hub>,
    #[serde(default)]
    pub channels: Vec<Channel>,
    #[serde(default)]
    pub stations: Vec<Station>,
}

fn usb() -> String {
    "usb".into()
}

/// The user's own file.
pub const OWN: &str = "own.json";

/// A channel's frequency matches within this (kHz): the lists give
/// carriers to 0.1 kHz, some to the dial's whole kHz.
const KHZ_TOLERANCE: f64 = 0.55;

/// Whether `address` is written by `pattern` (`#` any digit).
fn matches(pattern: &str, address: &str) -> bool {
    pattern.len() == address.len()
        && pattern
            .bytes()
            .zip(address.bytes())
            .all(|(p, a)| p == a || (p == b'#' && a.is_ascii_digit()))
}

/// The centre of a Maidenhead locator's square (2, 4, 6 or 8 characters).
pub fn grid_centre(loc: &str) -> Option<(f64, f64)> {
    let b = loc.trim().to_ascii_uppercase().into_bytes();
    if b.len() < 2 || b.len() > 8 || !b.len().is_multiple_of(2) {
        return None;
    }
    let (mut lon, mut lat) = (-180.0, -90.0);
    let (mut w, mut h) = (360.0, 180.0);
    for (i, pair) in b.chunks(2).enumerate() {
        let (base, n) = match i {
            0 => (b'A', 18.0),
            1 | 3 => (b'0', 10.0),
            _ => (b'A', 24.0),
        };
        let (x, y) = (pair[0].wrapping_sub(base), pair[1].wrapping_sub(base));
        if f64::from(x) >= n || f64::from(y) >= n {
            return None;
        }
        w /= n;
        h /= n;
        lon += f64::from(x) * w;
        lat += f64::from(y) * h;
    }
    Some((lat + h / 2.0, lon + w / 2.0))
}

/// The lists in the folder.
#[derive(Debug, Clone, Default)]
pub struct Lists {
    /// `own.json` first (the user's names win), then by file name.
    pub nets: Vec<Network>,
    /// The files that did not read, with why.
    pub errors: Vec<String>,
}

impl Lists {
    /// The folder under the message folder.
    pub fn dir(base: &Path) -> PathBuf {
        base.join("lists")
    }

    /// Read the folder, writing the built-in seed into it when it does not
    /// exist yet (a file the user removed later stays removed).
    pub fn load(base: &Path) -> Self {
        let dir = Self::dir(base);
        let mut l = Self::default();
        if !dir.exists()
            && let Err(e) = write_seed(&dir)
        {
            l.errors.push(format!("{}: {e}", dir.display()));
            l.nets = super::SEED
                .iter()
                .filter_map(|(_, text)| serde_json::from_str(text).ok())
                .collect();
            return l;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
            .map(|d| {
                d.filter_map(|e| e.ok().map(|e| e.path()))
                    .filter(|p| p.extension().is_some_and(|x| x == "json"))
                    .collect()
            })
            .unwrap_or_default();
        files.sort_by_key(|p| (p.file_name().is_none_or(|n| n != OWN), p.clone()));
        for p in files {
            match std::fs::read_to_string(&p)
                .map_err(|e| e.to_string())
                .and_then(|t| serde_json::from_str::<Network>(&t).map_err(|e| e.to_string()))
            {
                Ok(n) => l.nets.push(n),
                Err(e) => l.errors.push(format!("{}: {e}", p.display())),
            }
        }
        l
    }

    /// The stations an address is, with their networks, in list order.
    pub fn stations(&self, address: &str) -> Vec<(&Network, &Station)> {
        self.nets
            .iter()
            .flat_map(|n| n.stations.iter().map(move |s| (n, s)))
            .filter(|(_, s)| matches(&s.address, address))
            .collect()
    }

    /// The networks with a channel at `khz`.
    pub fn networks_at(&self, khz: f64) -> Vec<&Network> {
        self.nets
            .iter()
            .filter(|n| {
                n.channels
                    .iter()
                    .any(|c| (c.khz - khz).abs() <= KHZ_TOLERANCE)
            })
            .collect()
    }

    /// Who an address is and how far: the first station the lists know
    /// (a network on `khz` preferred), its position, else its grid, else
    /// its network's hub (approximate); an unknown amateur call sign by its
    /// country (approximate). None for an address nobody knows.
    pub fn resolve(&self, address: &str, khz: f64, home: Option<(f64, f64)>) -> Option<StationRef> {
        let mut found = self.stations(address);
        found.sort_by_key(|(n, _)| {
            !n.channels
                .iter()
                .any(|c| (c.khz - khz).abs() <= KHZ_TOLERANCE)
        });
        let mut r = match found.first() {
            Some((n, s)) => {
                let own = s.lat.zip(s.lon);
                let grid = grid_centre(&s.grid);
                let hub = n.hub.as_ref().map(|h| (h.lat, h.lon));
                StationRef {
                    address: address.to_string(),
                    net: n.name.clone(),
                    who: s.who.clone(),
                    place: s.place.clone(),
                    pos: own.or(grid).or(hub),
                    km: None,
                    // a 4-character square is 1 by 2 degrees
                    approx: own.is_none() && (grid.is_none() || s.grid.trim().len() < 6),
                }
            }
            None if prefix::is_call_sign(address) => {
                let c = prefix::country(address)?;
                StationRef {
                    address: address.to_string(),
                    net: String::new(),
                    who: String::new(),
                    place: c.name.clone(),
                    pos: Some((c.lat, c.lon)),
                    km: None,
                    approx: true,
                }
            }
            None => return None,
        };
        if let (Some((a, b)), Some((c, d))) = (home, r.pos) {
            r.km = Some(crate::dsc::geo::distance_km(a, b, c, d));
        }
        Some(r)
    }
}

/// The seed into a new folder.
fn write_seed(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for (name, text) in super::SEED {
        std::fs::write(dir.join(name), text)?;
    }
    Ok(())
}

fn write_via_temp(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

// ── the user's own ──────────────────────────────────────────────────────

fn own_path(base: &Path) -> PathBuf {
    Lists::dir(base).join(OWN)
}

fn read_own(base: &Path) -> Result<Network, String> {
    match std::fs::read_to_string(own_path(base)) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{OWN}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Network {
            name: "Own".into(),
            what: "The user's channels and stations".into(),
            sideband: usb(),
            ..Network::default()
        }),
        Err(e) => Err(format!("{OWN}: {e}")),
    }
}

fn write_own(base: &Path, n: &Network) -> Result<(), String> {
    let dir = Lists::dir(base);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let text = serde_json::to_string_pretty(n).map_err(|e| e.to_string())?;
    write_via_temp(&own_path(base), text.as_bytes())
}

/// Add a station to `own.json`, or replace the one of the same address.
pub fn add_own_station(base: &Path, s: Station) -> Result<(), String> {
    let mut n = read_own(base)?;
    n.stations.retain(|o| o.address != s.address);
    n.stations.push(s);
    write_own(base, &n)
}

/// Add a channel to `own.json`, or relabel the one on the same frequency.
pub fn add_own_channel(base: &Path, c: Channel) -> Result<(), String> {
    let mut n = read_own(base)?;
    n.channels.retain(|o| (o.khz - c.khz).abs() > 0.05);
    n.channels.push(c);
    n.channels.sort_by(|a, b| a.khz.total_cmp(&b.khz));
    write_own(base, &n)
}

// ── [Update] ────────────────────────────────────────────────────────────

/// A list on the web and how to read it.
pub struct Source {
    pub name: &'static str,
    pub url: &'static str,
    /// The files it writes start with this (one per network); on a good
    /// fetch the earlier ones it no longer has are removed.
    pub prefix: &'static str,
    parse: fn(&str, &str) -> Result<Vec<Network>, String>,
}

/// The sources checked in step 1 (spec 60.10).
pub const SOURCES: [Source; 3] = [
    Source {
        name: "KiwiSDR ALE_2G",
        url: "https://raw.githubusercontent.com/jks-prv/Beagle_SDR_GPS/master/web/extensions/ALE_2G/ALE_nets.cjson",
        prefix: "kiwisdr-",
        parse: parse_kiwi,
    },
    Source {
        name: "Utility World",
        url: "http://www.ominous-valve.com/ale-list.txt",
        prefix: "utility-world",
        parse: parse_utility_world,
    },
    Source {
        name: "HFLink",
        url: "http://hflink.com/channels/",
        prefix: "hflink",
        parse: parse_hflink,
    },
];

/// A file name for a network: lower case, the rest `-`.
fn file_stem(name: &str) -> String {
    let s: String = name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    s.split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-")
}

/// KiwiSDR's `ALE_nets.cjson`: JSON with `//` comment lines; groups of
/// networks, each `[0 (a scan entry), "lsb"?, kHz...]`.
pub fn parse_kiwi(text: &str, date: &str) -> Result<Vec<Network>, String> {
    let json: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    let v: serde_json::Value =
        serde_json::from_str(&json).map_err(|e| format!("not the list: {e}"))?;
    let groups = v.as_object().ok_or("not the list: no groups")?;
    let mut nets = Vec::new();
    for (group, members) in groups {
        let Some(members) = members.as_object() else {
            continue;
        };
        for (name, freqs) in members {
            let Some(freqs) = freqs.as_array() else {
                continue;
            };
            let lsb = freqs.iter().any(|f| f.as_str() == Some("lsb"));
            let mut channels: Vec<Channel> = freqs
                .iter()
                .filter_map(serde_json::Value::as_f64)
                .filter(|&k| k > 0.0)
                .map(|khz| Channel {
                    khz,
                    label: String::new(),
                })
                .collect();
            channels.sort_by(|a, b| a.khz.total_cmp(&b.khz));
            channels.dedup_by(|a, b| a.khz == b.khz);
            if channels.is_empty() {
                continue;
            }
            let name = name.replace('_', " ").trim().to_string();
            nets.push(Network {
                name: name.clone(),
                what: format!("{group}: {name}"),
                source: format!("KiwiSDR ALE_2G extension, {}", SOURCES[0].url),
                date: date.into(),
                sideband: if lsb { "lsb" } else { "usb" }.into(),
                channels,
                ..Network::default()
            });
        }
    }
    if nets.len() < 10 {
        return Err(format!("not the list ({} networks)", nets.len()));
    }
    Ok(nets)
}

/// Utility World's ALE list, part 2: `address <tab> agency <tab> who`
/// lines, one network of stations (no channels).
pub fn parse_utility_world(text: &str, date: &str) -> Result<Vec<Network>, String> {
    let mut part2 = false;
    let mut stations = Vec::new();
    for line in text.lines() {
        if line.starts_with("2: ") {
            part2 = true;
            continue;
        }
        if line.starts_with("3: ") {
            break;
        }
        if !part2 || !line.contains('\t') || line.starts_with(char::is_whitespace) {
            continue;
        }
        let f: Vec<&str> = line
            .split('\t')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .collect();
        let Some(address) = f.first().filter(|a| a.len() <= 15) else {
            continue;
        };
        let address = address.to_ascii_uppercase();
        if !address
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'#' || c == b'@' || c == b'?')
        {
            continue;
        }
        stations.push(Station {
            address,
            who: f.get(1).copied().unwrap_or_default().to_string(),
            note: f.get(2..).map(|r| r.join(", ")).unwrap_or_default(),
            ..Station::default()
        });
    }
    if stations.len() < 100 {
        return Err(format!("not the list ({} addresses)", stations.len()));
    }
    Ok(vec![Network {
        name: "Utility World".into(),
        what: "Who the ALE addresses heard by listeners are, worldwide".into(),
        source: format!("Utility World ALE list, {}", SOURCES[1].url),
        date: date.into(),
        sideband: usb(),
        note: "Addresses as heard; many are old, and a 3-letter one may be a misread longer one."
            .into(),
        stations,
        ..Network::default()
    }])
}

/// The cells of the rows of an HTML table, tags and entities taken out.
fn table_rows(html: &str) -> Vec<Vec<String>> {
    let lower = html.to_ascii_lowercase();
    let mut rows = Vec::new();
    let mut at = 0;
    while let Some(s) = lower[at..].find("<tr") {
        let s = at + s;
        let e = lower[s..].find("</tr").map_or(lower.len(), |e| s + e);
        let mut cells = Vec::new();
        let mut c = s;
        while let Some(o) = lower[c..e].find("<td") {
            let o = c + o;
            let Some(gt) = lower[o..e].find('>') else {
                break;
            };
            let body = o + gt + 1;
            let end = lower[body..e].find("</td").map_or(e, |x| body + x);
            cells.push(strip_tags(&html[body..end]));
            c = end;
        }
        rows.push(cells);
        at = e.max(s + 3);
    }
    rows
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for ch in s.chars() {
        match ch {
            '<' => tag = true,
            '>' => tag = false,
            c if !tag => out.push(c),
            _ => {}
        }
    }
    out.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// HFLink's channel matrix: the rows `kHz | USB | ALE | channel | name |
/// nets...`, one network of channels labelled `03D HFN/HFL`.
pub fn parse_hflink(html: &str, date: &str) -> Result<Vec<Network>, String> {
    let mut channels = Vec::new();
    for c in table_rows(html) {
        if c.len() < 5 || c[2] != "ALE" {
            continue;
        }
        let Ok(khz) = c[0].parse::<f64>() else {
            continue;
        };
        let mut nets: Vec<&str> = c[5..]
            .iter()
            .map(String::as_str)
            .filter(|n| matches!(*n, "HFL" | "HFN"))
            .collect();
        nets.dedup();
        let label = if nets.is_empty() {
            c[3].clone()
        } else {
            format!("{} {}", c[3], nets.join("/"))
        };
        channels.push(Channel { khz, label });
    }
    channels.sort_by(|a, b| a.khz.total_cmp(&b.khz));
    channels.dedup_by(|a, b| a.khz == b.khz);
    if channels.len() < 10 {
        return Err(format!(
            "not the channel matrix ({} channels)",
            channels.len()
        ));
    }
    Ok(vec![Network {
        name: "HFLink".into(),
        what: "Amateur radio ALE channels (HFN, HFL nets), worldwide".into(),
        source: format!("HFLINK worldwide channel matrix, {}", SOURCES[2].url),
        date: date.into(),
        sideband: usb(),
        channels,
        ..Network::default()
    }])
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

/// What `[Update]` did with one source: the networks written, or why the
/// last good copy was kept.
#[derive(Debug, Clone, PartialEq)]
pub struct Updated {
    pub source: &'static str,
    pub result: Result<usize, String>,
}

/// `[Update]`: fetch every source and write its networks into the folder
/// (`date` is today, YYYY-MM-DD). A source that fails to fetch or parse
/// keeps its files. Blocks; call it on a thread.
pub fn update(base: &Path, date: &str) -> Vec<Updated> {
    update_with(base, date, get)
}

fn update_with(
    base: &Path,
    date: &str,
    get: impl Fn(&str) -> Result<Vec<u8>, String>,
) -> Vec<Updated> {
    let dir = Lists::dir(base);
    if !dir.exists() {
        let _ = write_seed(&dir);
    }
    SOURCES
        .iter()
        .map(|s| Updated {
            source: s.name,
            result: get(s.url)
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .and_then(|t| (s.parse)(&t, date))
                .and_then(|nets| write_source(&dir, s.prefix, &nets)),
        })
        .collect()
}

/// A source's networks into the folder, replacing its earlier files.
fn write_source(dir: &Path, prefix: &str, nets: &[Network]) -> Result<usize, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let one = nets.len() == 1;
    let mut written = Vec::new();
    for n in nets {
        let stem = if one {
            prefix.trim_end_matches('-').to_string()
        } else {
            format!("{prefix}{}", file_stem(&n.name))
        };
        let name = format!("{stem}.json");
        let text = serde_json::to_string_pretty(n).map_err(|e| e.to_string())?;
        write_via_temp(&dir.join(&name), text.as_bytes())?;
        written.push(name);
    }
    if !one && let Ok(d) = std::fs::read_dir(dir) {
        for e in d.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(prefix) && name.ends_with(".json") && !written.contains(&name) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(nets.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("shellsdr-ale-lists-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_seed_is_written_once_and_read_back() {
        let base = dir("seed");
        let l = Lists::load(&base);
        assert!(l.errors.is_empty(), "{:?}", l.errors);
        assert_eq!(l.nets.len(), super::super::SEED.len());
        let pla = l.resolve("PLA", 11226.0, Some((54.69, 25.28))).unwrap();
        assert_eq!(pla.net, "HFGCS");
        assert!(!pla.approx);
        let km = pla.km.unwrap();
        assert!((4000.0..5000.0).contains(&km), "Lajes from Vilnius: {km}");
        // a file the user removes stays removed
        std::fs::remove_file(Lists::dir(&base).join("hflink.json")).unwrap();
        assert_eq!(Lists::load(&base).nets.len(), super::super::SEED.len() - 1);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn own_stations_come_first_and_call_signs_have_a_country() {
        let base = dir("own");
        let _ = Lists::load(&base);
        add_own_station(
            &base,
            Station {
                address: "PLA".into(),
                who: "Lajes, my name".into(),
                ..Station::default()
            },
        )
        .unwrap();
        add_own_station(
            &base,
            Station {
                address: "SL3ZXB".into(),
                grid: "JP70".into(),
                ..Station::default()
            },
        )
        .unwrap();
        add_own_channel(
            &base,
            Channel {
                khz: 14109.0,
                label: "mine".into(),
            },
        )
        .unwrap();
        let l = Lists::load(&base);
        assert_eq!(l.nets[0].name, "Own");
        assert_eq!(l.stations("PLA").len(), 2);
        // on its channel the HFGCS station wins; elsewhere the user's name
        assert_eq!(l.resolve("PLA", 11226.0, None).unwrap().net, "HFGCS");
        assert_eq!(
            l.resolve("PLA", 7000.0, None).unwrap().who,
            "Lajes, my name"
        );
        let zxb = l.resolve("SL3ZXB", 14109.0, None).unwrap();
        assert!(zxb.approx, "a 4-character square");
        let (lat, lon) = zxb.pos.unwrap();
        assert!(
            (lat - 60.5).abs() < 0.01 && (lon - 15.0).abs() < 0.01,
            "{lat} {lon}"
        );
        let ly = l.resolve("LY2BIS", 14109.0, Some((54.69, 25.28))).unwrap();
        assert_eq!((ly.place.as_str(), ly.approx), ("Lithuania", true));
        assert!(ly.km.unwrap() < 1.0);
        assert!(l.resolve("XQZ", 14109.0, None).is_none());
        assert_eq!(l.networks_at(14109.0)[0].name, "Own");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn grid_locators() {
        assert_eq!(grid_centre("JJ00"), Some((0.5, 1.0)));
        let (lat, lon) = grid_centre("KO24pq").unwrap();
        assert!(
            (lat - 54.6875).abs() < 1e-9 && (lon - 25.2917).abs() < 1e-3,
            "{lat} {lon}"
        );
        assert_eq!(grid_centre("ZZ00"), None);
        assert_eq!(grid_centre("K"), None);
        assert_eq!(grid_centre(""), None);
    }

    #[test]
    fn series_addresses() {
        assert!(matches("00#", "007"));
        assert!(!matches("00#", "00A"));
        assert!(!matches("00#", "0071"));
    }

    const KIWI: &str = r#"{
// a comment
    "Amateur": {
        "Ham": [0, 3596, 7102, 14109],
// http://example
        "MARS": [0, 2217, 4007]
    },
    "Govt": {
        "TWN AF":   [0, "lsb", 4632, 6755],
        "UN_MINURSO": [0, 3338, 5835],
        "A": [0, 1], "B": [0, 2], "C": [0, 3], "D": [0, 4], "E": [0, 5], "F": [0, 6], "G": [0, 7]
    }
}"#;

    #[test]
    fn the_kiwisdr_list() {
        let nets = parse_kiwi(KIWI, "2026-12-08").unwrap();
        assert_eq!(nets.len(), 11);
        let twn = nets.iter().find(|n| n.name == "TWN AF").unwrap();
        assert_eq!(twn.sideband, "lsb");
        assert_eq!(twn.channels.len(), 2);
        assert!(
            nets.iter()
                .any(|n| n.name == "UN MINURSO" && n.what == "Govt: UN MINURSO")
        );
        assert!(parse_kiwi("<html>moved</html>", "").is_err());
    }

    #[test]
    fn the_utility_world_list() {
        let mut t = String::from(
            "1: Agencies\nPLA\t\tUSAF\nignored\n2: Call Signs (\"Addresses\")\n=====\nSome prose\twith a tab\n",
        );
        for i in 0..120 {
            t += &format!("A{i:02}\t\tCBP\t\tUH-60 #{i}\n");
        }
        t += "00#\t\tUSCG\t\tHC-130J 200#\n010MDR\tARINC UrgentLink\tMarina Del Rey, CA\n3: Appendixes\nZZZ\t\tlater\n";
        let n = &parse_utility_world(&t, "2026-12-08").unwrap()[0];
        assert_eq!(n.stations.len(), 122);
        let l = Lists {
            nets: vec![n.clone()],
            errors: vec![],
        };
        let s = l.resolve("007", 5000.0, None).unwrap();
        assert_eq!((s.who.as_str(), s.pos), ("USCG", None));
        assert_eq!(l.stations("010MDR")[0].1.note, "Marina Del Rey, CA");
        assert!(l.stations("ZZZ").is_empty() && l.stations("PLA").is_empty());
    }

    #[test]
    fn the_hflink_matrix() {
        let row = |khz: &str, kind: &str, ch: &str, nets: &str| {
            format!(
                "<tr height=15><td class=x><b>{khz}</b></td><td>USB</td><td><b>{kind}</b></td><td>{ch}</td><td>{ch}{kind}</td>{nets}</tr>\n"
            )
        };
        let mut html = String::from("<table>");
        for i in 0..12 {
            html += &row(
                &format!("{}.0", 3000 + i),
                "ALE",
                &format!("03{i}"),
                "<td>HFN</td><td>HFN</td><td>HFL</td>",
            );
        }
        html += &row("14109.0", "ALE", "14B", "<td>HFL</td><td></td>");
        html += &row("14110.0", "SEL", "14C", "");
        let n = &parse_hflink(&html, "2026-12-08").unwrap()[0];
        assert_eq!(n.channels.len(), 13);
        assert_eq!(n.channels[0].label, "030 HFN/HFL");
        assert_eq!(
            n.channels[12],
            Channel {
                khz: 14109.0,
                label: "14B HFL".into()
            }
        );
    }

    #[test]
    fn update_keeps_the_last_good_copy() {
        let base = dir("update");
        let good_kiwi = KIWI.to_string();
        let fake = |kiwi: Option<String>| {
            move |url: &str| -> Result<Vec<u8>, String> {
                if url.contains("Beagle") {
                    kiwi.clone()
                        .map(String::into_bytes)
                        .ok_or_else(|| "timed out".to_string())
                } else {
                    Ok(b"<html>moved</html>".to_vec())
                }
            }
        };
        let r = update_with(&base, "2026-12-08", fake(Some(good_kiwi.clone())));
        assert_eq!(r[0].result, Ok(11));
        assert!(r[1].result.is_err() && r[2].result.is_err());
        let l = Lists::load(&base);
        // the seed's HFLink is kept: its fetch did not read
        assert!(
            l.nets
                .iter()
                .any(|n| n.name == "HFLink" && n.date == "2019-07-15")
        );
        assert!(l.nets.iter().any(|n| n.name == "UN MINURSO"));
        assert!(Lists::dir(&base).join("kiwisdr-un-minurso.json").is_file());
        // a failed fetch keeps them; a good one without a network removes it
        let r = update_with(&base, "2026-12-09", fake(None));
        assert_eq!(r[0].result, Err("timed out".into()));
        assert!(Lists::dir(&base).join("kiwisdr-un-minurso.json").is_file());
        let fewer = good_kiwi.replace("\"UN_MINURSO\": [0, 3338, 5835],", "");
        assert_eq!(
            update_with(&base, "2026-12-10", fake(Some(fewer)))[0].result,
            Ok(10)
        );
        assert!(!Lists::dir(&base).join("kiwisdr-un-minurso.json").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The copies fetched in step 1, when they are at hand (not committed).
    #[test]
    fn the_real_lists_parse_when_present() {
        let web = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/ale-research/web");
        let read = |f: &str| {
            std::fs::read(web.join(f))
                .ok()
                .map(|b| String::from_utf8_lossy(&b).into_owned())
        };
        if let Some(t) = read("ALE_nets.cjson") {
            assert!(parse_kiwi(&t, "").unwrap().len() >= 50);
        }
        if let Some(t) = read("ale-list.txt") {
            assert!(parse_utility_world(&t, "").unwrap()[0].stations.len() > 2000);
        }
        if let Some(t) = read("hflink_channels.html") {
            assert!(parse_hflink(&t, "").unwrap()[0].channels.len() >= 30);
        }
    }
}
