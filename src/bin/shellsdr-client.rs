//! `shellsdr-client` (0.5.0-b, spec 56): the network client, a window into
//! a sharing ShellSDR (`shellsdr::gui::client`). On Windows a window
//! program (no console); what goes wrong before the window opens is written
//! to `client.log` beside `client.toml`.
#![cfg_attr(windows, windows_subsystem = "windows")]

fn main() {
    if std::env::args()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("shellsdr-client {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let dir = directories::BaseDirs::new()
        .map(|b| b.config_dir().to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."))
        .join("ShellSDR");
    if let Err(e) = shellsdr::gui::client::run(dir.clone()) {
        eprintln!("shellsdr-client: {e}");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("client.log"), format!("{e}\n"));
        std::process::exit(1);
    }
}
