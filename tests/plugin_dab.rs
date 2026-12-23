//! The DAB plugin (DBL-DAB, a separate project) on a recording through the
//! whole app: its proc, its service, its view's tabs and records. Ignored:
//! it needs the plugin built and a DAB baseband recording.
//!
//!   DAB_LIB=../DBL-DAB/target/release/libdbl_dab.so DAB_IQ=rec.wav \
//!   DAB_HZ=225648000 cargo test --release --test plugin_dab -- --ignored --nocapture

use std::path::PathBuf;

use num_complex::Complex32;
use shellsdr::app::AppState;
use shellsdr::source::file::IqReader;
use shellsdr::vfo::types::{self, plugin};

fn screen(s: &mut AppState) -> String {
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
#[ignore = "needs DAB_LIB (the DBL-DAB plugin) and DAB_IQ (a recording)"]
fn the_dab_plugin_on_a_recording() {
    let (Ok(lib), Ok(iq)) = (std::env::var("DAB_LIB"), std::env::var("DAB_IQ")) else {
        eprintln!("SKIPPED: DAB_LIB and DAB_IQ not given");
        return;
    };
    let hz: f64 = std::env::var("DAB_HZ")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(225_648_000.0);
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let base = root.join("target/plugins/test-run-dab");
    let _ = std::fs::remove_dir_all(&base);
    let dir = base.join("plugins");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&lib, dir.join("libdbl_dab.so")).unwrap();
    assert!(plugin::load_from(std::slice::from_ref(&dir)));

    let mut s = AppState::with_mock_source();
    s.rec_dir = base.join("rec").display().to_string();
    s.plugins.config_dir = Some(base.join("config"));
    s.center_freq.retune(hz as u64);
    s.radio.set_type("DAB");
    assert_eq!(s.radio.active().vfo_type, "DAB");
    s.radio.active_mut_freq(hz as u64);
    s.select_work_tab(shellsdr::config::WorkAreaTab::Vfo);
    s.vfo_view_visible = true;
    let utc: f64 = std::env::var("DAB_UTC")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_639_664_804.0);
    s.now_secs = utc as u64;
    s.sync_plugins(utc as i64, false);

    let t = types::usable("DAB").unwrap();
    let mut st = s.radio.active().type_settings();
    st.insert("_vfo_hz".into(), hz.into());
    st.insert("_center_hz".into(), hz.into());
    let rate = 2_048_000.0;
    let mut p = t.build_processor(&st, rate, 0.0);
    let mut r = IqReader::open(std::path::Path::new(&iq)).unwrap();
    let mut buf = vec![Complex32::new(0.0, 0.0); 204_800];
    let mut k = 0;
    loop {
        let n = r.read(&mut buf).unwrap();
        if n == 0 {
            break;
        }
        let now = utc + k as f64 * 0.1;
        p.mark(now, false);
        p.process(&buf[..n]);
        s.receive_vfo_data(None, p.take_data(), now);
        s.now_secs = now as u64;
        s.sync_plugins(now as i64, true);
        k += 1;
    }
    assert!(p.stereo(), "a stereo service");
    for tab in ["services", "now", "slide", "ensemble"] {
        s.plugin_command(&format!("tab:{tab}"));
        println!("──── {tab}\n{}", screen(&mut s));
    }
    let book = &s.plugin_svc().unwrap().book;
    assert!(
        book.records.len() >= 5,
        "the services heard: {}",
        book.records.len()
    );
}
