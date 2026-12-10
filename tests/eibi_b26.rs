//! The user's EiBi B26 schedule and README (spec 54). Ignored: the files
//! are not in the repository. Run with
//! `EIBI_DIR=<folder> cargo test --test eibi_b26 -- --ignored --nocapture`.

use shellsdr::bookmarks::model::UtcNow;
use shellsdr::eibi::{OnAir, Readme, Schedule, decode};

fn dir() -> std::path::PathBuf {
    std::env::var("EIBI_DIR")
        .unwrap_or_else(|_| "/media/VIETA/sp/Desktop/Dokumentai/Advanced/MANO/RADIJA".into())
        .into()
}

#[test]
#[ignore]
fn the_b26_files_read_and_group() {
    let path = dir().join("freq-b26.txt");
    let t = std::time::Instant::now();
    let s = Schedule::parse(&decode(&std::fs::read(&path).unwrap()));
    let parse_ms = t.elapsed().as_secs_f64() * 1000.0;
    let readme_path = shellsdr::eibi::readme::find_next_to(&path).unwrap();
    let t = std::time::Instant::now();
    let r = Readme::parse(&decode(&std::fs::read(readme_path).unwrap()));
    let readme_ms = t.elapsed().as_secs_f64() * 1000.0;
    println!(
        "{} lines ({} bad) into {} entries, {} strings: {parse_ms:.1} ms; README {readme_ms:.1} ms: \
         {} languages, {} countries, {} targets, {} site countries",
        s.lines,
        s.bad,
        s.entries.len(),
        s.strings.len(),
        r.languages.len(),
        r.countries.len(),
        r.targets.len(),
        r.sites.len()
    );
    assert_eq!(s.lines, 8385);
    assert_eq!(s.bad, 0);
    assert_eq!(s.header.season, "B26");
    assert_eq!(s.header.valid_until, Some((2027, 3, 28)));
    assert!((3300..3400).contains(&s.entries.len()));
    assert_eq!(r.countries["LTU"], "Lithuania");
    assert!(r.sites.len() > 150);
    // every site code of the schedule resolves, but for unknown ones
    let mut missing = std::collections::BTreeSet::new();
    let mut slots = 0;
    for e in &s.entries {
        for sl in &e.slots {
            slots += 1;
            if s.site(e, sl, &r).is_none() {
                missing.insert(format!("{}:{}", s.s(e.itu), s.s(sl.site)));
            }
        }
    }
    println!(
        "{} of {slots} slots without a site: {:?}",
        missing.len(),
        missing.iter().take(40).collect::<Vec<_>>()
    );
    // 765 kHz at 21:00 on a Friday, from near Vilnius
    let now = UtcNow {
        hhmm: 2100,
        weekday: 5,
    };
    for i in s.near(765.0, 2.0) {
        let e = &s.entries[i];
        println!(
            "{:7} {:?} {:24} {} {} {} {:?} km",
            e.khz,
            s.on_air(e, now),
            s.s(e.station),
            s.languages(e),
            s.times(e),
            s.targets(e),
            s.distance_km(e, &r, (54.84, 23.83), now).map(|k| k.round())
        );
    }
    let cnr = s
        .near(765.0, 0.1)
        .map(|i| &s.entries[i])
        .find(|e| s.s(e.station).starts_with("CNR5"))
        .unwrap();
    assert_eq!(s.times(cnr), "2055-1705");
    assert_eq!(s.on_air(cnr, now), OnAir::Yes);
}

/// The module and the page on the real files, drawn (look with
/// `--nocapture`).
#[test]
#[ignore]
fn the_module_and_the_page_on_the_b26_files() {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use shellsdr::app::AppState;
    let mut s = AppState {
        location: Some((54.84, 23.83)),
        utc: UtcNow {
            hhmm: 2100,
            weekday: 5,
        },
        ..Default::default()
    };
    s.stations.cfg.on_strip = true;
    s.stations
        .set_path(dir().join("freq-b26.txt").display().to_string());
    for _ in 0..400 {
        s.sync_stations(false);
        if s.stations.data.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(s.stations.data.is_some(), "{:?}", s.stations.note);
    s.tune_active_to(765_000);
    s.sync_stations(false);
    s.nav.focus = shellsdr::ui::nav::Focus::Stations;
    s.nav.collapsed.source = true;
    s.nav.collapsed.bookmarks = true;
    s.nav.collapsed.schedule = true;
    s.nav.collapsed.report = true;
    s.nav.collapsed.bandplan = true;
    let draw = |s: &mut AppState| {
        let mut t = Terminal::new(TestBackend::new(170, 50)).unwrap();
        t.draw(|f| shellsdr::ui::render::render(f, s)).unwrap();
        let b = t.backend().buffer().clone();
        let rows: Vec<String> = (0..50)
            .map(|y| (0..170).map(|x| b[(x, y)].symbol().to_string()).collect())
            .collect();
        rows.join("\n")
    };
    let screen = draw(&mut s);
    println!("{screen}");
    assert!(screen.contains("At 765 kHz:"));
    assert!(screen.contains("CNR5 Cross-Strait"));
    s.stations_request(shellsdr::eibi::module::StationsRequest::OpenPage);
    let screen = draw(&mut s);
    println!("{screen}");
    assert!(screen.contains("Stations: manager"));
    // a search typed as keys on the page: letters are text, not shortcuts
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
    s.stations_page_fkey(7);
    assert!(s.text_capture());
    for c in "TaiWan".chars() {
        let k = KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE);
        let a = if s.text_capture() {
            shellsdr::ui::run::translate_text_key(k)
        } else {
            shellsdr::ui::run::translate_key(k)
        };
        shellsdr::ui::run::apply_action(&mut s, a.unwrap());
    }
    shellsdr::ui::run::apply_action(&mut s, shellsdr::ui::run::Action::Enter);
    s.sync_stations(false);
    s.stations_page_fkey(9);
    let screen = draw(&mut s);
    println!("{screen}");
    assert!(screen.contains("Radio Taiwan Int."), "taiwan found");
    assert!(screen.contains("Time slot Local:"), "the details");
    assert!(screen.contains("Mandarin (M)"), "short language names");
    assert!(!s.text_capture(), "Enter ends typing");
    // the module: names only
    s.close_page();
    s.nav.focus = shellsdr::ui::nav::Focus::Stations;
    shellsdr::ui::run::apply_action(&mut s, shellsdr::ui::run::Action::Find);
    for c in "taiwan".chars() {
        shellsdr::ui::run::apply_action(&mut s, shellsdr::ui::run::Action::Char(c));
    }
    s.sync_stations(false);
    let screen = draw(&mut s);
    println!("{screen}");
    assert!(screen.contains("Found "), "the module's search");
}

/// `[Update]` against eibispace.de, into a temporary folder.
#[test]
#[ignore]
fn update_downloads_the_season() {
    let dir = std::env::temp_dir().join(format!("shellsdr-eibi-update-{}", std::process::id()));
    let d = shellsdr::eibi::update::download(&dir, (2026, 12, 4)).unwrap();
    assert_eq!(d.readme_error, None);
    let p = d.path;
    assert!(p.ends_with("freq-b26.txt"));
    let l = shellsdr::eibi::module::load(&p).unwrap();
    println!(
        "{} entries, README: {}",
        l.schedule.entries.len(),
        l.readme.is_some()
    );
    assert!(l.schedule.entries.len() > 1000);
    assert!(l.readme.is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

/// How the B26 stations are tuned (spec 54.13): the file marks no utility
/// station's mode, so names and bands decide.
#[test]
#[ignore]
fn the_b26_stations_tunings() {
    use shellsdr::eibi::tuning::Tuning;
    use shellsdr::vfo::model::Mode;
    let s = Schedule::parse(&decode(&std::fs::read(dir().join("freq-b26.txt")).unwrap()));
    let mut count = std::collections::BTreeMap::new();
    for e in &s.entries {
        *count.entry(e.tuning.label()).or_insert(0) += 1;
    }
    println!("{count:?}");
    if std::env::var("EIBI_LIST").is_ok() {
        let mut names = std::collections::BTreeMap::new();
        for e in &s.entries {
            *names
                .entry((e.tuning.label(), s.s(e.station).to_string()))
                .or_insert(0) += 1;
        }
        for ((t, n), c) in names {
            println!("{t}\t{c}\t{n}");
        }
    }
    let of = |name: &str| {
        s.entries
            .iter()
            .find(|e| s.s(e.station) == name)
            .unwrap_or_else(|| panic!("{name}"))
            .tuning
    };
    assert_eq!(of("Shannon Aeradio I"), Tuning::Voice(Mode::Usb));
    assert_eq!(of("Romaradio IAR"), Tuning::Voice(Mode::Usb));
    assert_eq!(of("VOK Labrador Coastguard"), Tuning::Voice(Mode::Usb));
    assert_eq!(of("Shannon Volmet"), Tuning::Voice(Mode::Usb));
    assert_eq!(of("DWD Pinneberg Met Fax"), Tuning::Fax);
    assert_eq!(of("DWD 1 Pinneberg RTTY"), Tuning::Rtty);
    assert_eq!(of("Shannon HFDL (ID7)"), Tuning::Hfdl);
    assert_eq!(of("Radio Habana Cuba"), Tuning::Voice(Mode::Am));
    assert_eq!(of("Sound of Hope"), Tuning::Voice(Mode::Am));
}
