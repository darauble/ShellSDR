//! VFO type plugins (0.6.1-b, spec 47.16 step 1): the example plugins and
//! a C plugin built from the header in this test run are found, loaded,
//! refused with the reason (a newer ABI, a taken id), cut their channels
//! out of the band, get their blocks' time and gap, follow a retune, and a
//! failing plugin is disabled while ShellSDR keeps running. A decoder
//! plugin (0.6.2-b, step 2): its frames reach its service, which writes
//! records ShellSDR lists, and its view answers keys and menus.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use num_complex::Complex32;
use shellsdr::vfo::types::plugin::{self, run};
use shellsdr::vfo::types::{self, Availability, NativeOutput, Settings, VfoProcessor, VfoType};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

struct Built {
    dir: PathBuf,
    out: PathBuf,
    c: bool,
}

fn lib(name: &str) -> String {
    format!(
        "{}{name}.{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_EXTENSION
    )
}

/// Build the example plugins (their own workspace, `target/plugins`) and,
/// with a C compiler, the C plugin; put them in a plugin folder and load it.
fn built() -> &'static Built {
    static B: OnceLock<Built> = OnceLock::new();
    B.get_or_init(|| {
        let target = root().join("target").join("plugins");
        let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
        let st = Command::new(cargo)
            .args(["build", "--quiet", "--manifest-path"])
            .arg(root().join("examples/plugins/Cargo.toml"))
            .env("CARGO_TARGET_DIR", &target)
            .status()
            .expect("cargo runs");
        assert!(st.success(), "the example plugins build");
        let out = target.join("debug");
        // The test's own folder under target/ (/tmp may be a small tmpfs),
        // emptied at each run.
        let dir = target.join("test-run").join("plugins");
        let _ = std::fs::remove_dir_all(target.join("test-run"));
        std::fs::create_dir_all(&dir).unwrap();
        for (from, to) in [
            ("tone", "tone"),
            ("tone", "tone_copy"),
            ("faulty", "faulty"),
            ("beacon", "beacon"),
        ] {
            std::fs::copy(out.join(lib(from)), dir.join(lib(to))).unwrap();
        }
        let cc = |extra: &[&str], name: &str| {
            Command::new("cc")
                .args(["-shared", "-fPIC", "-Wall", "-Werror", "-I"])
                .arg(root().join("plugin-sdk/include"))
                .args(extra)
                .arg("-o")
                .arg(dir.join(lib(name)))
                .arg(root().join("tests/plugins/c_plugin.c"))
                .status()
                .is_ok_and(|s| s.success())
        };
        let c = cc(&[], "cmin") && cc(&["-DFUTURE_ABI"], "cfuture");
        if !c {
            eprintln!("SKIPPED: the C plugin (no C compiler)");
        }
        assert!(plugin::load_from(std::slice::from_ref(&dir)));
        Built { dir, out, c }
    })
}

fn entry(file: &str) -> &'static plugin::Entry {
    plugin::entries()
        .iter()
        .find(|e| e.file.file_name().and_then(|n| n.to_str()) == Some(&lib(file)))
        .unwrap_or_else(|| panic!("{file} listed"))
}

#[test]
fn plugins_are_loaded_or_refused_with_the_reason() {
    let b = built();
    assert_eq!(entry("tone").state_text(), "loaded");
    assert_eq!(entry("tone").id, "TONE");
    assert_eq!(entry("tone").version, "1.0.0");
    assert_eq!(entry("faulty").state_text(), "loaded");
    let copy = entry("tone_copy").state_text();
    assert!(
        copy.starts_with("type id TONE is taken by") && copy.ends_with(&lib("tone")),
        "{copy}"
    );
    if b.c {
        assert_eq!(entry("cmin").state_text(), "loaded");
        assert_eq!(
            entry("cfuture").state_text(),
            "built for plugin ABI 2.1, this ShellSDR has 1.1"
        );
    }
    let lines = plugin::report_lines().join("\n");
    assert!(lines.contains("TONE 1.0.0 by ShellSDR: loaded"), "{lines}");
    assert!(lines.contains("Tone (example: a CW receiver)"), "{lines}");
    assert!(lines.contains(&b.dir.join(lib("tone")).display().to_string()));
}

#[test]
fn a_plugin_type_follows_the_builtins_and_answers_as_a_type() {
    built();
    let ids: Vec<&str> = types::registry().iter().map(|t| t.id()).collect();
    let ale = ids.iter().position(|&i| i == types::ALE).unwrap();
    let tone = ids.iter().position(|&i| i == "TONE").unwrap();
    assert!(tone > ale, "{ids:?}");
    assert_eq!(ids.iter().filter(|&&i| i == "TONE").count(), 1);
    assert!(types::selectable_ids().contains(&"TONE"));
    let t = types::usable("TONE").unwrap();
    let mut s = Settings::new();
    t.normalize(&mut s, None);
    assert_eq!(s.get("pitch").and_then(|v| v.as_i64()), Some(700));
    s.insert("bandwidth".into(), 99_999.into());
    t.normalize(&mut s, Some("bandwidth"));
    assert_eq!(
        s.get("bandwidth").and_then(|v| v.as_i64()),
        Some(3000),
        "clamped"
    );
    assert_eq!(t.bandwidth_hz(&s), 3000.0);
    assert_eq!(t.mode_label(&s), "TONE");
    assert_eq!(t.summary(&s), "TONE 3000 Hz");
    assert_eq!(t.snap_hz(&s), 10);
    assert_eq!(t.native_output(), NativeOutput::Audio);
    assert!(t.plays_audio());
    assert_eq!(t.native_token(), "tone");
    let keys: Vec<String> = t.schema(&s).fields.into_iter().map(|f| f.key).collect();
    assert_eq!(keys, ["pitch", "bandwidth"]);
    assert_eq!(
        types::normalized("TONE", &Settings::new())
            .get("bandwidth")
            .and_then(|v| v.as_i64()),
        Some(500)
    );
}

const RATE: f64 = 250_000.0;
const CENTER: f64 = 7_000_000.0;

fn settings_at(vfo: f64) -> Settings {
    let mut s = types::normalized("TONE", &Settings::new());
    s.insert("_vfo_hz".into(), vfo.into());
    s.insert("_center_hz".into(), CENTER.into());
    s
}

fn carrier(hz: f64, n: usize) -> Vec<Complex32> {
    (0..n)
        .map(|i| {
            let p = std::f64::consts::TAU * (hz - CENTER) * i as f64 / RATE;
            Complex32::new(p.cos() as f32, p.sin() as f32) * 0.2
        })
        .collect()
}

/// Power of `x` at `f` Hz.
fn at(x: &[f32], f: f64, rate: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (i, &s) in x.iter().enumerate() {
        let p = std::f64::consts::TAU * f * i as f64 / rate;
        re += f64::from(s) * p.cos();
        im += f64::from(s) * p.sin();
    }
    (re * re + im * im) / (x.len() as f64).powi(2)
}

fn feed(p: &mut dyn VfoProcessor, iq: &[Complex32]) -> Vec<f32> {
    let mut audio = Vec::new();
    for c in iq.chunks(1250) {
        audio.extend(p.process(c));
    }
    audio
}

#[test]
fn the_tone_plugin_plays_a_carrier_at_its_pitch() {
    built();
    let vfo = 7_031_000.0;
    let t = types::usable("TONE").unwrap();
    let mut p = t.build_processor(&settings_at(vfo), RATE, vfo - CENTER);
    let audio = feed(p.as_mut(), &carrier(vfo, RATE as usize));
    assert!(
        (audio.len() as i64 - 48_000).abs() < 600,
        "{} samples of audio in a second",
        audio.len()
    );
    let tail = &audio[audio.len() / 2..];
    assert!(at(tail, 700.0, 48_000.0) > 1000.0 * at(tail, 1100.0, 48_000.0));
    let m = p.meters();
    assert!(
        m.level_db > -20.0 && m.agc_gain_db.is_some() && m.decoder.is_none(),
        "{m:?}"
    );
    let (ch, rate) = p.channel_iq();
    assert_eq!(rate, 12_000.0);
    assert!(!ch.is_empty());
    assert_eq!(p.channel_center_offset(), 0.0);
}

#[test]
fn a_retune_that_keeps_the_grant_keeps_the_proc() {
    built();
    let vfo = 7_031_000.0;
    let t = types::usable("TONE").unwrap();
    let mut p = t.build_processor(&settings_at(vfo), RATE, vfo - CENTER);
    feed(p.as_mut(), &carrier(vfo, 25_000));
    // the VFO moves 2 kHz: the same channel key and rate, so it follows
    assert!(p.retune(vfo + 2000.0, CENTER));
    let audio = feed(p.as_mut(), &carrier(vfo + 2000.0, RATE as usize));
    let tail = &audio[audio.len() / 2..];
    assert!(at(tail, 700.0, 48_000.0) > 1000.0 * at(tail, 1100.0, 48_000.0));
    // the center moves away until the VFO is outside the band: no channel
    assert!(!p.retune(vfo + 2000.0, CENTER + 200_000.0));
}

#[test]
fn a_c_plugin_gets_its_blocks_with_their_time_and_gap() {
    let b = built();
    if !b.c {
        return;
    }
    let lay = shellsdr_layout(&b.dir.join(lib("cmin")));
    use shellsdr_plugin::ffi::*;
    use std::mem::{offset_of, size_of};
    assert_eq!(
        lay,
        [
            size_of::<ssdr_block>(),
            size_of::<ssdr_frame>(),
            size_of::<ssdr_meters>(),
            size_of::<ssdr_host>(),
            size_of::<ssdr_plugin>(),
            offset_of!(ssdr_block, flags),
            offset_of!(ssdr_plugin, svc_create),
            offset_of!(ssdr_plugin, last_error),
        ],
        "the Rust mirror matches the header"
    );
    let t = types::usable("CMIN").unwrap();
    assert_eq!(t.native_output(), NativeOutput::Data);
    assert!(!t.plays_audio());
    let vfo = 6_950_000.0;
    let mut s = types::normalized("CMIN", &Settings::new());
    s.insert("_vfo_hz".into(), vfo.into());
    s.insert("_center_hz".into(), CENTER.into());
    let mut p = t.build_processor(&s, RATE, vfo - CENTER);
    p.mark(1_765_000_000.25, true);
    assert!(
        p.process(&carrier(vfo, 25_000)).is_empty(),
        "no audio asked"
    );
    let m = p.meters();
    assert_eq!(m.level_db, 1.0, "one call");
    assert_eq!(
        m.agc_gain_db,
        Some(1_765_000_000.25f64 as f32),
        "t0 as marked"
    );
    assert_eq!(m.decoder.unwrap().level, 1.0, "SSDR_GAP");
    p.process(&carrier(vfo, 25_000));
    let m = p.meters();
    assert_eq!(m.decoder.unwrap().level, 0.0, "no gap the next time");
    let t0 = f64::from(m.agc_gain_db.unwrap());
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs_f64();
    assert!(
        (t0 - now).abs() < 600.0,
        "unmarked: the wall clock ({t0} vs {now})"
    );
    let (ch, rate) = p.channel_iq();
    assert_eq!(rate, 7812.5, "250 kHz halved 5 times, inside 6 to 16 kHz");
    assert!((ch.len() as i64 - 781).abs() <= 2, "{}", ch.len());
}

fn shellsdr_layout(file: &Path) -> [usize; 8] {
    // SAFETY: the test's own C plugin.
    unsafe {
        let l = libloading::Library::new(file).unwrap();
        let f: libloading::Symbol<unsafe extern "C" fn(*mut usize)> =
            l.get(b"ssdr_test_layout\0").unwrap();
        let mut out = [0usize; 8];
        f(out.as_mut_ptr());
        out
    }
}

fn faulty(fail: &str) -> (&'static plugin::PluginType, Box<dyn VfoProcessor>) {
    let b = built();
    // a fresh instance each time: a failure disables only that one
    let t = run::load_one(&b.out.join(lib("faulty"))).unwrap();
    let mut s = Settings::new();
    t.normalize(&mut s, None);
    s.insert("fail".into(), fail.into());
    s.insert("_vfo_hz".into(), CENTER.into());
    s.insert("_center_hz".into(), CENTER.into());
    let p = t.build_processor(&s, RATE, 0.0);
    (t, p)
}

fn unavailable(t: &plugin::PluginType) -> String {
    match t.availability() {
        Availability::Unavailable(why) => why,
        Availability::Ok => panic!("still available"),
    }
}

#[test]
fn a_plugin_that_fails_is_disabled_and_shellsdr_goes_on() {
    let (t, mut p) = faulty("none");
    assert!(!p.process(&carrier(CENTER, 25_000)).is_empty());
    assert_eq!(t.availability(), Availability::Ok);

    let (t, mut p) = faulty("create");
    assert!(p.process(&carrier(CENTER, 25_000)).is_empty());
    let why = unavailable(t);
    assert_eq!(
        why,
        "plugin FAULTY failed: proc_create: create failed on purpose"
    );

    let (t, mut p) = faulty("process");
    assert!(p.process(&carrier(CENTER, 25_000)).is_empty(), "silent");
    let why = unavailable(t);
    assert!(
        why.starts_with("plugin FAULTY failed: proc_process: panic: index out of bounds"),
        "{why}"
    );
    assert!(
        p.process(&carrier(CENTER, 25_000)).is_empty(),
        "stays silent"
    );
    assert_eq!(p.meters(), Default::default());
    p.finish();

    let (t, mut p) = faulty("plan");
    assert!(p.process(&carrier(CENTER, 25_000)).is_empty());
    assert!(unavailable(t).contains("plan: panic: plan failed on purpose"));
}

/// A stereo 16-bit baseband WAV with a carrier at `hz`.
fn write_iq(path: &Path, rate: u32, center: f64, hz: f64, secs: f64) {
    let f = std::fs::File::create(path).unwrap();
    let mut w = shellsdr::record::wav::WavWriter::new(std::io::BufWriter::new(f), 2, rate).unwrap();
    let n = (f64::from(rate) * secs) as usize;
    let mut v = Vec::with_capacity(2 * n);
    for i in 0..n {
        let p = std::f64::consts::TAU * (hz - center) * i as f64 / f64::from(rate);
        v.push(0.3 * p.cos() as f32);
        v.push(0.3 * p.sin() as f32);
    }
    w.write_f32(&v).unwrap();
    w.finish("").unwrap();
}

#[test]
fn plugin_run_runs_a_plugin_on_a_recording() {
    let b = built();
    let wav = b.dir.parent().unwrap().join("tone.wav");
    let center = 7_000_000.0;
    write_iq(&wav, 96_000, center, 7_010_000.0, 2.0);
    let audio = b.dir.parent().unwrap().join("tone-audio.wav");
    let args = run::RunArgs {
        plugin: b.out.join(lib("tone")),
        iq: wav.clone(),
        vfo_hz: 7_010_000.0,
        center_hz: Some(center),
        settings: Some(r#"{"pitch": 600}"#.into()),
        audio: Some(audio.clone()),
    };
    let mut out = Vec::new();
    let sum = run::run(&args, &mut out).unwrap();
    let text = String::from_utf8(out).unwrap();
    assert!(sum.failure.is_none(), "{text}");
    assert!((sum.seconds - 2.0).abs() < 0.01, "{text}");
    assert!((sum.audio_samples as i64 - 96_000).abs() < 1000, "{text}");
    assert!(text.contains("plugin TONE 1.0.0"), "{text}");
    assert!(text.contains(r#""pitch":600"#), "{text}");
    assert!(
        text.contains(r#"grant {"channels":[{"key":"cw","hz":7010000.0,"rate_hz":12000.0}]"#),
        "{text}"
    );
    assert!(text.contains("% of one core"), "{text}");
    let info = std::fs::metadata(&audio).unwrap();
    assert!(info.len() > 150_000, "the audio WAV");

    let bad = run::RunArgs {
        plugin: b.out.join(lib("faulty")),
        settings: Some(r#"{"fail": "process"}"#.into()),
        audio: None,
        ..args
    };
    let mut out = Vec::new();
    let sum = run::run(&bad, &mut out).unwrap();
    assert!(sum.failure.is_some());
    assert!(
        String::from_utf8(out)
            .unwrap()
            .contains("FAILED: proc_process: panic")
    );
}

/// Noise with a carrier `on` between `from` and `to` (s) at `hz`.
fn burst_iq(n: usize, hz: f64, from: f64, to: f64, seed: &mut u32) -> Vec<Complex32> {
    let mut noise = || {
        *seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (*seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
    };
    (0..n)
        .map(|i| {
            let t = i as f64 / RATE;
            let c = if t >= from && t < to {
                let p = std::f64::consts::TAU * (hz - CENTER) * i as f64 / RATE;
                Complex32::new(p.cos() as f32, p.sin() as f32) * 0.2
            } else {
                Complex32::new(0.0, 0.0)
            };
            c + Complex32::new(noise(), noise()) * 0.002
        })
        .collect()
}

/// Run `iq` through `p` in blocks stamped from `utc`; the data it made.
fn decode(p: &mut dyn VfoProcessor, iq: &[Complex32], utc: f64) -> Vec<types::DataItem> {
    let mut out = Vec::new();
    for (k, c) in iq.chunks(5000).enumerate() {
        p.mark(utc + (k * 5000) as f64 / RATE, false);
        p.process(c);
        out.extend(p.take_data());
    }
    p.finish();
    out.extend(p.take_data());
    out
}

fn screen(s: &mut shellsdr::app::AppState) -> String {
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    let (w, h) = (160, 48);
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    shellsdr::ui::screen::prepare(s, ratatui::layout::Rect::new(0, 0, w, h));
    t.draw(|f| shellsdr::ui::render::render(f, s)).unwrap();
    let b = t.backend().buffer().clone();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| b[(x, y)].symbol().to_string())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn a_decoder_plugin_writes_records_and_its_view_answers_commands() {
    use shellsdr::app::{AppState, PromptTarget};
    use shellsdr::vfo::types::DataItem;
    built();
    let base = root().join("target/plugins/test-run/beacon");
    let _ = std::fs::remove_dir_all(&base);
    let vfo = 7_030_000u64;
    let mut s = AppState::with_mock_source();
    s.rec_dir = base.join("rec").display().to_string();
    s.plugins.config_dir = Some(base.join("config"));
    s.center_freq.retune(CENTER as u64);
    s.radio.set_type("BEACON");
    assert_eq!(s.radio.active().vfo_type, "BEACON");
    s.radio.active_mut_freq(vfo);
    s.select_work_tab(shellsdr::config::WorkAreaTab::Vfo);
    s.vfo_view_visible = true;
    // 2026-12-10 12:00:00 UTC: the day file is that local day's
    let utc = 1_796_904_000.0;
    s.now_secs = utc as u64;
    s.sync_plugins(utc as i64, false);
    assert!(s.plugin_svc().is_some(), "the service runs");
    assert!(s.plugin_view_shown());

    // the proc finds a burst 300 Hz above the VFO; its frame reaches the
    // service, which writes a record
    let t = types::usable("BEACON").unwrap();
    let mut st = s.radio.active().type_settings();
    st.insert("_vfo_hz".into(), (vfo as f64).into());
    st.insert("_center_hz".into(), CENTER.into());
    let mut p = t.build_processor(&st, RATE, vfo as f64 - CENTER);
    let mut seed = 1;
    let iq = burst_iq(RATE as usize * 2, vfo as f64 + 300.0, 0.5, 1.2, &mut seed);
    let items = decode(p.as_mut(), &iq, utc);
    let data = items
        .iter()
        .filter(|i| matches!(i, DataItem::PluginFrame { kind: 0, .. }))
        .count();
    assert_eq!(data, 1, "one burst");
    s.receive_vfo_data(None, items, utc);
    let book = &s.plugin_svc().unwrap().book;
    assert_eq!(book.records.len(), 1);
    let r = &book.records[0];
    assert_eq!(r["mode"], "beacon");
    assert_eq!(r["khz"], 7030.3);
    assert_eq!(r["vfo"], "Master");
    assert!(
        r["utc"]
            .as_str()
            .unwrap()
            .starts_with("2026-12-10T12:00:00"),
        "{r}"
    );
    // the type's recordings folder as it is, no subfolder (0.6.34-b)
    let day = base.join("rec").join(format!("{}.ndjson", book.day()));
    let file = std::fs::read_to_string(&day).unwrap();
    assert!(
        file.starts_with(r#"{"v":1,"mode":"beacon","utc":"2026-12-10T12:00:00Z","#),
        "{file}"
    );

    // the view: its tab with the record, its status, its F-keys
    let sc = screen(&mut s);
    assert!(sc.contains("[Bursts (1)]"), "{sc}");
    assert!(sc.contains("bursts: 1 this run  watching: none"), "{sc}");
    assert!(sc.contains("7030.3"), "{sc}");
    assert!(sc.contains("4Watch"), "{sc}");

    // watch the burst's frequency (`w`, the plugin's letter): kept in its
    // preferences file
    s.nav.focus = shellsdr::ui::nav::Focus::WorkArea;
    assert!(s.plugin_key(shellsdr::ui::run::Action::Char('w')));
    let prefs = std::fs::read_to_string(base.join("config/plugins/BEACON.json")).unwrap();
    assert_eq!(prefs, r#"{"watch":[7030.3]}"#);
    let sc = screen(&mut s);
    assert!(sc.contains("watching 7030.3 kHz"), "{sc}");

    // a burst on a watched frequency: the banner and the bell
    let items = decode(p.as_mut(), &iq, utc + 60.0);
    s.receive_vfo_data(None, items, utc + 60.0);
    assert!(s.plugin_take_bell());
    let sc = screen(&mut s);
    assert!(sc.contains("WATCH 7030.3 kHz"), "{sc}");
    assert!(sc.contains("[Bursts (2)]"), "{sc}");
    s.plugin_click_banner();
    assert!(!screen(&mut s).contains("WATCH 7030.3 kHz"));

    // a prompt the plugin asks for; its answer goes back as a command
    s.plugin_command("watch_add");
    assert_eq!(s.prompt_target, Some(PromptTarget::PluginEffect));
    s.prompt = Some(shellsdr::ui::prompt::TextPrompt::new("x", "7040"));
    s.prompt_confirm();
    assert!(s.prompt.is_none());
    let prefs = std::fs::read_to_string(base.join("config/plugins/BEACON.json")).unwrap();
    assert_eq!(prefs, r#"{"watch":[7030.3,7040.0]}"#);

    // ShellSDR's own: search (nothing matches, Esc clears), the filter menu
    s.plugin_command("search");
    assert_eq!(s.prompt_target, Some(PromptTarget::PluginSearch));
    s.prompt = Some(shellsdr::ui::prompt::TextPrompt::new(
        "x",
        "nothing like it",
    ));
    s.prompt_confirm();
    assert!(s.plugin_rows().is_empty());
    assert!(s.plugin_key(shellsdr::ui::run::Action::Escape));
    assert_eq!(s.plugin_rows().len(), 2);
    let menus = s.plugin_menus();
    let filter = menus.iter().find(|m| m.title == "Filter").unwrap();
    assert!(
        filter.items.iter().any(|i| i.cmd == "filter:vfo=Master"),
        "{filter:?}"
    );

    // tune: the effect moves the active VFO
    s.plugin_command("tune");
    assert_eq!(s.radio.active().frequency_hz, 7_030_300);

    // 0.6.3-b: the other tab kinds
    // a table: the frequencies heard, the cursor on its row's key
    s.plugin_command("tab:freqs");
    let sc = screen(&mut s);
    assert!(
        sc.contains("[Frequencies]") && sc.contains("1 rows"),
        "{sc}"
    );
    assert!(sc.contains("7030.3       2"), "{sc}");
    assert_eq!(s.plugin_row_key().as_deref(), Some("7030.3"));
    s.radio.active_mut_freq(vfo);
    assert!(s.plugin_key(shellsdr::ui::run::Action::Enter));
    assert_eq!(
        s.radio.active().frequency_hz,
        7_030_300,
        "Enter tunes to the row"
    );
    // text: the service's log, the tail
    s.plugin_command("tab:log");
    let sc = screen(&mut s);
    assert!(sc.contains("UTC  7030.3 kHz  0.72 s"), "{sc}");
    // the channels from the procs' status frames
    s.plugin_command("tab:chans");
    let sc = screen(&mut s);
    assert!(sc.contains("1 channels") && sc.contains("carrier"), "{sc}");
    // the plugin's own plot rows
    let rows = s.plugin_plot_rows("spec").expect("plot rows");
    assert_eq!(rows.last.len(), 64);
    s.plugin_command("tab:spec");
    let sc = screen(&mut s);
    assert!(sc.contains("the plugin's own rows"), "{sc}");
    // the channel plot's markers: a click picks the draggable mark, the
    // next places it; a click elsewhere is the plugin's
    s.plugin_command("tab:chan");
    screen(&mut s);
    s.plugin_plot_click(510.0, 20.0);
    assert_eq!(
        s.plugin_svc().unwrap().ui.marker_pick.as_deref(),
        Some("mark")
    );
    s.plugin_plot_click(800.0, 20.0);
    let sc = screen(&mut s);
    assert!(sc.contains("the mark is at +800 Hz"), "{sc}");
    s.plugin_plot_click(-2000.0, 20.0);
    assert!(screen(&mut s).contains("-2000 Hz from the VFO (chan)"));
    // a picture: made by the service, drawn, saved as PNG
    s.plugin_command("map");
    s.plugin_command("tab:map");
    let sc = screen(&mut s);
    assert!(sc.contains("Bursts by time of day and SNR  288×60"), "{sc}");
    assert!(sc.contains('▀'), "{sc}");
    let pngs: Vec<_> = std::fs::read_dir(base.join("rec"))
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
        .collect();
    assert_eq!(pngs.len(), 1, "the map saved");
    // a window: the map's pixels as a picture overlay, fitted
    s.pixel_pictures = true;
    shellsdr::ui::screen::prepare(&mut s, ratatui::layout::Rect::new(0, 0, 160, 48));
    let (_, hits) = shellsdr::ui::screen::render_offscreen(&s, 160, 48);
    use shellsdr::remote::picture::SLOT_PLUGIN;
    assert!(hits.overlays.iter().any(|o| matches!(
        o,
        shellsdr::remote::wire::Overlay::Picture {
            slot: SLOT_PLUGIN,
            fit: true,
            ..
        }
    )));
    let px = hits
        .pictures
        .iter()
        .find(|p| p.slot == SLOT_PLUGIN)
        .unwrap();
    assert_eq!(
        (px.width, px.height, px.rgb),
        (288, 60, false),
        "all of it fits"
    );
    s.pixel_pictures = false;

    // another type for the VFO: the service stops
    s.radio.set_type(types::VOICE);
    s.sync_plugins(utc as i64, false);
    assert!(s.plugins.running.is_empty());
}
