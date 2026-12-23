//! `shellsdr-client` (0.5.0-b, spec 56): a window into a sharing ShellSDR
//! and nothing else, no receiver of its own (the Windows build). It opens
//! on a list of named servers (name, address, token, audio), connects to
//! one and shows its screen under a bar of its own: `[Disconnect]`, the
//! link's speed, the audio's compression, mute and volume. A lost link or
//! `[Disconnect]` comes back to the list with the reason.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crossbeam_channel::Receiver;
use eframe::egui::{self, FontId, Vec2};

use crate::remote::viewer::{Pending, Viewer, WindowReq};
use crate::source::model::{NET_BITRATES, NET_DEFAULT_BITRATE, bitrate_label};

use super::{Down, paint};

use crate::remote::wire::DEFAULT_PORT;

/// A saved server.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Host {
    /// What the user calls it: "ShellSDR on the Pi, HFDL".
    pub name: String,
    /// `host:port` (the port may be left out).
    pub addr: String,
    pub token: String,
    /// Opus bit rate (`NET_BITRATES`); 0: PCM.
    pub bitrate: u32,
}

impl Default for Host {
    fn default() -> Self {
        Self {
            name: String::new(),
            addr: String::new(),
            token: String::new(),
            bitrate: NET_DEFAULT_BITRATE,
        }
    }
}

impl Host {
    /// The name shown: its own, else the address.
    pub fn label(&self) -> &str {
        if self.name.trim().is_empty() {
            self.addr.trim()
        } else {
            self.name.trim()
        }
    }
}

/// What the client remembers (`client.toml` in ShellSDR's config folder:
/// `%APPDATA%\ShellSDR` on Windows, `~/.config/ShellSDR` on Linux).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct ClientPrefs {
    pub font_size: f32,
    pub width: f32,
    pub height: f32,
    /// The server picked last (its place in `hosts`).
    pub last: Option<usize>,
    pub hosts: Vec<Host>,
}

impl Default for ClientPrefs {
    fn default() -> Self {
        Self {
            font_size: 14.0,
            width: 1400.0,
            height: 900.0,
            last: None,
            hosts: Vec::new(),
        }
    }
}

impl ClientPrefs {
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        if let Ok(s) = toml::to_string(self) {
            let _ = crate::bookmarks::model::atomic_write(path, &s);
        }
    }
}

/// The server list and the form beside it (no egui: tested alone).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostForm {
    /// The selected server, if the form shows a saved one.
    pub selected: Option<usize>,
    /// The form's fields.
    pub edit: Host,
}

impl HostForm {
    /// Open on the server picked last.
    pub fn new(prefs: &ClientPrefs) -> Self {
        let mut f = Self::default();
        if let Some(i) = prefs.last.filter(|i| *i < prefs.hosts.len()) {
            f.select(prefs, i);
        }
        f
    }

    pub fn select(&mut self, prefs: &ClientPrefs, i: usize) {
        if let Some(h) = prefs.hosts.get(i) {
            self.selected = Some(i);
            self.edit = h.clone();
        }
    }

    /// `[New]`: an empty form.
    pub fn new_host(&mut self) {
        self.selected = None;
        self.edit = Host::default();
    }

    /// Whether the form differs from the saved server it shows (or is a new
    /// one with something typed).
    pub fn changed(&self, prefs: &ClientPrefs) -> bool {
        match self.selected.and_then(|i| prefs.hosts.get(i)) {
            Some(h) => *h != self.trimmed(),
            None => self.edit != Host::default(),
        }
    }

    fn trimmed(&self) -> Host {
        Host {
            name: self.edit.name.trim().to_string(),
            addr: self.edit.addr.trim().to_string(),
            token: self.edit.token.trim().to_string(),
            bitrate: self.edit.bitrate,
        }
    }

    /// `[Save]`: the form into the list (a new entry, or over the selected
    /// one); Err says what is missing.
    pub fn save(&mut self, prefs: &mut ClientPrefs) -> Result<usize, String> {
        let h = self.trimmed();
        if h.addr.is_empty() {
            return Err("enter the server's address (host or host:port)".into());
        }
        let i = match self.selected.filter(|i| *i < prefs.hosts.len()) {
            Some(i) => {
                prefs.hosts[i] = h.clone();
                i
            }
            None => {
                prefs.hosts.push(h.clone());
                prefs.hosts.len() - 1
            }
        };
        self.selected = Some(i);
        self.edit = h;
        prefs.last = Some(i);
        Ok(i)
    }

    /// `[Delete]`: remove the selected server.
    pub fn delete(&mut self, prefs: &mut ClientPrefs) {
        if let Some(i) = self.selected.filter(|i| *i < prefs.hosts.len()) {
            prefs.hosts.remove(i);
            prefs.last = None;
            self.new_host();
        }
    }

    /// `[Connect]`: what to connect to. A server with a name is saved first
    /// (so it is in the list next time); one without is used as typed.
    pub fn connect(&mut self, prefs: &mut ClientPrefs) -> Result<Host, String> {
        let h = self.trimmed();
        if h.addr.is_empty() {
            return Err("enter the server's address (host or host:port)".into());
        }
        if self.selected.is_some() || !h.name.is_empty() {
            self.save(prefs)?;
        }
        Ok(h)
    }
}

/// Which screen the window shows.
enum Screen {
    Form,
    /// `Viewer::connect` runs on a thread (it waits for the server).
    Connecting {
        host: Host,
        rx: Receiver<Result<Pending, String>>,
    },
    Viewing(Box<Session>),
}

/// An open window into a server.
struct Session {
    host: Host,
    v: Viewer,
    plots: paint::Plots,
    down: Down,
    /// The size last sent (cols, rows).
    sent: (u16, u16),
    volume: f32,
    muted: bool,
    bitrate: u32,
    /// A change the server refused.
    note: Option<String>,
}

/// The window.
struct ClientApp {
    prefs: ClientPrefs,
    path: PathBuf,
    form: HostForm,
    screen: Screen,
    /// What happened last (a failed connection, why a window closed).
    status: Option<String>,
    show_token: bool,
}

/// The bar's height in points.
const BAR: f32 = 28.0;

impl ClientApp {
    fn font(&self) -> FontId {
        FontId::monospace(self.prefs.font_size)
    }

    fn cell(&self, ctx: &egui::Context) -> Vec2 {
        let f = self.font();
        ctx.fonts_mut(|fonts| Vec2::new(fonts.glyph_width(&f, 'M'), fonts.row_height(&f)))
    }

    /// The cols and rows the screen area has room for.
    fn grid_size(&self, ctx: &egui::Context) -> (u16, u16) {
        let cell = self.cell(ctx);
        let size = ctx.content_rect().size() - Vec2::new(0.0, BAR);
        (
            (size.x / cell.x).floor().max(40.0) as u16,
            (size.y / cell.y).floor().max(12.0) as u16,
        )
    }

    fn start(&mut self, ctx: &egui::Context, host: Host) {
        let (cols, rows) = self.grid_size(ctx);
        let token = Some(host.token.clone()).filter(|t| !t.is_empty());
        let req = WindowReq {
            addr: host.addr.clone(),
            token,
            cols,
            rows,
            overlays: true,
            bins: 2048,
            bitrate: host.bitrate,
            audio_target: Default::default(),
            audio_tap: false,
        };
        let (tx, rx) = crossbeam_channel::bounded(1);
        let c = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Viewer::connect(&req));
            c.request_repaint();
        });
        self.status = None;
        self.screen = Screen::Connecting { host, rx };
    }

    fn form_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let mut connect = None;
        ui.add_space(8.0);
        ui.heading("ShellSDR Client");
        ui.label("A window into a ShellSDR that shares its screen (Source module: Share).");
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            // the saved servers
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.strong("Servers");
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_min_size(Vec2::new(280.0, 260.0));
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        if self.prefs.hosts.is_empty() {
                            ui.weak("(none saved yet: fill in the form and [Save])");
                        }
                        for i in 0..self.prefs.hosts.len() {
                            let h = &self.prefs.hosts[i];
                            let r = ui.selectable_label(
                                self.form.selected == Some(i),
                                format!("{}\n    {}", h.label(), h.addr),
                            );
                            if r.clicked() {
                                self.form.select(&self.prefs, i);
                                self.prefs.last = Some(i);
                            }
                            if r.double_clicked() {
                                connect = Some(());
                            }
                        }
                    });
                });
                ui.horizontal(|ui| {
                    if ui.button("New").clicked() {
                        self.form.new_host();
                    }
                    let can = self.form.selected.is_some();
                    if ui.add_enabled(can, egui::Button::new("Delete")).clicked() {
                        self.form.delete(&mut self.prefs);
                        self.prefs.save(&self.path);
                    }
                });
            });
            ui.add_space(16.0);
            // the form
            ui.vertical(|ui| {
                egui::Grid::new("host")
                    .num_columns(2)
                    .spacing([8.0, 8.0])
                    .show(ui, |ui| {
                        ui.label("Name");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.form.edit.name)
                                .hint_text("ShellSDR on the Pi, HFDL")
                                .desired_width(320.0),
                        );
                        ui.end_row();
                        ui.label("Address");
                        let a = ui.add(
                            egui::TextEdit::singleline(&mut self.form.edit.addr)
                                .hint_text(format!("192.168.1.20:{DEFAULT_PORT}"))
                                .desired_width(320.0),
                        );
                        if a.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            connect = Some(());
                        }
                        ui.end_row();
                        ui.label("Token");
                        ui.horizontal(|ui| {
                            let t = ui.add(
                                egui::TextEdit::singleline(&mut self.form.edit.token)
                                    .password(!self.show_token)
                                    .hint_text("as set on the server")
                                    .desired_width(240.0),
                            );
                            if t.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                connect = Some(());
                            }
                            ui.checkbox(&mut self.show_token, "show");
                        });
                        ui.end_row();
                        ui.label("Audio");
                        egui::ComboBox::from_id_salt("bitrate")
                            .selected_text(bitrate_label(self.form.edit.bitrate))
                            .show_ui(ui, |ui| {
                                for b in NET_BITRATES {
                                    ui.selectable_value(
                                        &mut self.form.edit.bitrate,
                                        b,
                                        bitrate_label(b),
                                    );
                                }
                            });
                        ui.end_row();
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Connect").clicked() {
                        connect = Some(());
                    }
                    let can = self.form.changed(&self.prefs);
                    if ui.add_enabled(can, egui::Button::new("Save")).clicked() {
                        match self.form.save(&mut self.prefs) {
                            Ok(_) => {
                                self.prefs.save(&self.path);
                                self.status = None;
                            }
                            Err(e) => self.status = Some(e),
                        }
                    }
                });
                ui.add_space(8.0);
                if let Some(s) = &self.status {
                    ui.colored_label(egui::Color32::from_rgb(0xe0, 0x80, 0x60), s);
                }
            });
        });
        if connect.is_some() {
            match self.form.connect(&mut self.prefs) {
                Ok(h) => {
                    self.prefs.save(&self.path);
                    self.start(ctx, h);
                }
                Err(e) => self.status = Some(e),
            }
        }
    }

    /// Change the audio's bit rate (the bar's list, Alt+C).
    fn set_bitrate(s: &mut Session, b: u32) {
        let before = s.bitrate;
        s.bitrate = b;
        match s.v.set_audio(b) {
            Ok(()) => {
                s.note = None;
                s.host.bitrate = b;
            }
            Err(e) => {
                s.bitrate = before;
                s.note = Some(e);
            }
        }
    }

    /// A key of the bar (as the terminal's window has them); true to
    /// disconnect.
    fn bar_key(s: &mut Session, k: BarKey) -> bool {
        match k {
            BarKey::Disconnect => return true,
            BarKey::Mute => {
                s.muted = !s.muted;
                s.v.set_volume(if s.muted { 0.0 } else { s.volume });
            }
            BarKey::Audio => {
                let n = NET_BITRATES.len();
                let i = NET_BITRATES
                    .iter()
                    .position(|b| *b == s.bitrate)
                    .unwrap_or(2);
                Self::set_bitrate(s, NET_BITRATES[(i + 1) % n]);
            }
            BarKey::VolUp | BarKey::VolDown => {
                let d = if k == BarKey::VolUp { 0.1 } else { -0.1 };
                s.volume = (s.volume + d).clamp(0.0, 1.0);
                if !s.muted {
                    s.v.set_volume(s.volume);
                }
            }
        }
        false
    }

    fn bar_ui(s: &mut Session, ui: &mut egui::Ui) -> bool {
        let mut disconnect = false;
        ui.horizontal_centered(|ui| {
            if ui
                .button("Disconnect  F12")
                .on_hover_text("F12 or Ctrl+]")
                .clicked()
            {
                disconnect = true;
            }
            ui.separator();
            ui.label(format!("{}  ({})", s.host.label(), s.v.host));
            ui.separator();
            if let Some(bps) = s.v.link_bps() {
                ui.label(format!("Link {}", crate::remote::viewer::fmt_bps(bps)));
                ui.separator();
            }
            let mut chosen = s.bitrate;
            egui::ComboBox::from_id_salt("audio")
                .selected_text(s.v.audio())
                .show_ui(ui, |ui| {
                    for b in NET_BITRATES {
                        ui.selectable_value(&mut chosen, b, bitrate_label(b));
                    }
                })
                .response
                .on_hover_text("Alt+C: the next");
            if chosen != s.bitrate {
                Self::set_bitrate(s, chosen);
            }
            if ui
                .toggle_value(&mut s.muted, "Mute  Alt+M")
                .on_hover_text("Alt+M")
                .changed()
            {
                s.v.set_volume(if s.muted { 0.0 } else { s.volume });
            }
            if ui
                .add(egui::Slider::new(&mut s.volume, 0.0..=1.0).show_value(false))
                .on_hover_text("Ctrl+Up / Ctrl+Down")
                .changed()
                && !s.muted
            {
                s.v.set_volume(s.volume);
            }
            if let Some(n) = &s.note {
                ui.separator();
                ui.colored_label(egui::Color32::from_rgb(0xe0, 0x80, 0x60), n);
            }
        });
        disconnect
    }
}

/// The bar's keys, the same as in a terminal's window (`viewer_loop`):
/// F12 or Ctrl+] disconnect, Alt+M mute, Alt+C the next audio, Ctrl+Up /
/// Ctrl+Down the volume (0.6.10-b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BarKey {
    Disconnect,
    Mute,
    Audio,
    VolUp,
    VolDown,
}

fn bar_key_of(key: egui::Key, m: egui::Modifiers) -> Option<BarKey> {
    use egui::Key as K;
    let alt = m.alt && !m.ctrl;
    match key {
        K::F12 => Some(BarKey::Disconnect),
        // Ctrl+] (Ctrl+5 is the shared screen's module 5, spec 68)
        K::CloseBracket if m.ctrl => Some(BarKey::Disconnect),
        K::M if alt => Some(BarKey::Mute),
        K::C if alt => Some(BarKey::Audio),
        K::ArrowUp if m.ctrl && !m.shift => Some(BarKey::VolUp),
        K::ArrowDown if m.ctrl && !m.shift => Some(BarKey::VolDown),
        _ => None,
    }
}

/// Keys the server never gets: the text size (Ctrl+= / Ctrl+- / Ctrl+0)
/// and the bar's keys.
fn is_window_key(key: egui::Key, m: egui::Modifiers) -> bool {
    (m.ctrl
        && matches!(
            key,
            egui::Key::Equals | egui::Key::Plus | egui::Key::Minus | egui::Key::Num0
        ))
        || bar_key_of(key, m).is_some()
}

impl eframe::App for ClientApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // the window's size and text size, remembered
        let zoom = ctx.input(|i| {
            let c = i.modifiers.ctrl;
            if c && (i.key_pressed(egui::Key::Equals) || i.key_pressed(egui::Key::Plus)) {
                1.0
            } else if c && i.key_pressed(egui::Key::Minus) {
                -1.0
            } else if c && i.key_pressed(egui::Key::Num0) {
                14.0 - self.prefs.font_size
            } else {
                0.0
            }
        });
        if zoom != 0.0 && matches!(self.screen, Screen::Viewing(_)) {
            self.prefs.font_size = (self.prefs.font_size + zoom).clamp(8.0, 32.0);
        }
        let size = ctx.content_rect().size();
        if zoom != 0.0
            || (size.x - self.prefs.width).abs() > 1.0
            || (size.y - self.prefs.height).abs() > 1.0
        {
            self.prefs.width = size.x;
            self.prefs.height = size.y;
            self.prefs.save(&self.path);
        }

        // a connection that finished opening
        if let Screen::Connecting { host, rx } = &self.screen
            && let Ok(r) = rx.try_recv()
        {
            let host = host.clone();
            self.screen = match r.and_then(Pending::start) {
                Ok(v) => {
                    let bitrate = host.bitrate;
                    Screen::Viewing(Box::new(Session {
                        host,
                        v,
                        plots: paint::Plots::default(),
                        down: Down::default(),
                        sent: (0, 0),
                        volume: 1.0,
                        muted: false,
                        bitrate,
                        note: None,
                    }))
                }
                Err(e) => {
                    self.status = Some(format!("{}: {e}", host.label()));
                    Screen::Form
                }
            };
        }
        // a window the server closed
        if let Screen::Viewing(s) = &self.screen
            && let Some(why) = s.v.closed()
        {
            self.status = Some(format!("{}: {why}", s.host.label()));
            self.screen = Screen::Form;
        }

        match &mut self.screen {
            Screen::Form => {
                egui::CentralPanel::default().show(ui, |ui| self.form_ui(&ctx, ui));
            }
            Screen::Connecting { host, .. } => {
                let label = host.label().to_string();
                let mut cancel = false;
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.add_space(40.0);
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.label(format!("Connecting to {label}…"));
                        cancel = ui.button("Cancel").clicked();
                    });
                });
                if cancel {
                    // the thread's result is dropped with the channel
                    self.screen = Screen::Form;
                }
            }
            Screen::Viewing(_) => {
                let (cols, rows) = self.grid_size(&ctx);
                let cell = self.cell(&ctx);
                let font = self.font();
                let Screen::Viewing(s) = &mut self.screen else {
                    return;
                };
                let pressed: Vec<BarKey> = ctx.input(|i| {
                    i.events
                        .iter()
                        .filter_map(|e| match e {
                            egui::Event::Key {
                                key,
                                pressed: true,
                                repeat: false,
                                modifiers,
                                ..
                            } => bar_key_of(*key, *modifiers),
                            _ => None,
                        })
                        .collect()
                });
                let mut disconnect = false;
                for k in pressed {
                    disconnect |= Self::bar_key(s, k);
                }
                egui::Panel::top("bar")
                    .exact_size(BAR)
                    .show(ui, |ui| disconnect |= Self::bar_ui(s, ui));
                if (cols, rows) != s.sent {
                    s.v.resize(cols, rows);
                    s.sent = (cols, rows);
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(paint::DEFAULT_BG))
                    .show(ui, |ui| {
                        let area = ui.max_rect();
                        let grid = s.v.grid();
                        let events = super::screen(
                            ui,
                            area,
                            cell,
                            &font,
                            &grid,
                            &s.v.overlays(),
                            &s.v.pictures(),
                            s.v.take_rows(),
                            &mut s.plots,
                            &mut s.down,
                            is_window_key,
                        );
                        for e in events {
                            s.v.input(e);
                        }
                    });
                if disconnect {
                    // the audio choice made in the bar is kept
                    let h = s.host.clone();
                    if let Some(i) = self.form.selected
                        && self.prefs.hosts.get(i).is_some_and(|x| x.addr == h.addr)
                    {
                        self.prefs.hosts[i].bitrate = h.bitrate;
                        self.form.edit.bitrate = h.bitrate;
                        self.prefs.save(&self.path);
                    }
                    self.status = Some(format!("Disconnected from {}", h.label()));
                    self.screen = Screen::Form;
                }
            }
        }
        ctx.request_repaint_after(Duration::from_millis(50));
    }
}

/// Run the client until its window closes. `config_dir`: ShellSDR's config
/// folder (`client.toml` is kept there).
pub fn run(config_dir: PathBuf) -> Result<(), String> {
    super::preflight()?;
    let path = config_dir.join("client.toml");
    let prefs = ClientPrefs::load(&path);
    let options = eframe::NativeOptions {
        viewport: {
            let v = egui::ViewportBuilder::default()
                .with_title("ShellSDR Client")
                .with_app_id("shellsdr-client")
                .with_inner_size([prefs.width, prefs.height]);
            match super::icon::icon() {
                Some(i) => v.with_icon(std::sync::Arc::new(i)),
                None => v,
            }
        },
        // Windows: Direct3D (with its software fallback), as a machine
        // without a GPU driver, a virtual one too, has only OpenGL 1.1
        #[cfg(windows)]
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    let form = HostForm::new(&prefs);
    eframe::run_native(
        "ShellSDR Client",
        options,
        Box::new(move |cc| {
            super::set_fonts(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::dark());
            Ok(Box::new(ClientApp {
                prefs,
                path,
                form,
                screen: Screen::Form,
                status: None,
                show_token: false,
            }))
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_bar_keys_are_the_terminal_windows() {
        use egui::{Key, Modifiers};
        let none = Modifiers::NONE;
        assert_eq!(bar_key_of(Key::F12, none), Some(BarKey::Disconnect));
        assert_eq!(
            bar_key_of(Key::CloseBracket, Modifiers::CTRL),
            Some(BarKey::Disconnect)
        );
        assert_eq!(bar_key_of(Key::M, Modifiers::ALT), Some(BarKey::Mute));
        assert_eq!(bar_key_of(Key::C, Modifiers::ALT), Some(BarKey::Audio));
        assert_eq!(
            bar_key_of(Key::ArrowUp, Modifiers::CTRL),
            Some(BarKey::VolUp)
        );
        assert_eq!(
            bar_key_of(Key::ArrowDown, Modifiers::CTRL),
            Some(BarKey::VolDown)
        );
        // the server keeps its own keys
        assert_eq!(bar_key_of(Key::M, none), None);
        assert_eq!(bar_key_of(Key::ArrowUp, none), None);
        assert_eq!(
            bar_key_of(Key::ArrowUp, Modifiers::CTRL | Modifiers::SHIFT),
            None
        );
        assert!(is_window_key(Key::F12, none) && is_window_key(Key::M, Modifiers::ALT));
        assert!(!is_window_key(Key::F2, none));
    }

    fn host(name: &str, addr: &str) -> Host {
        Host {
            name: name.into(),
            addr: addr.into(),
            token: "t".into(),
            bitrate: 32_000,
        }
    }

    #[test]
    fn servers_are_added_changed_and_deleted() {
        let mut p = ClientPrefs::default();
        let mut f = HostForm::new(&p);
        assert!(!f.changed(&p));
        assert!(f.save(&mut p).is_err(), "no address");
        f.edit = host(" Pi HFDL ", " 10.0.0.2:7373 ");
        assert!(f.changed(&p));
        assert_eq!(f.save(&mut p), Ok(0));
        assert_eq!(p.hosts[0].name, "Pi HFDL", "trimmed");
        assert!(!f.changed(&p));
        // a second one, then the first renamed
        f.new_host();
        f.edit = host("Shed", "shed.local");
        f.save(&mut p).unwrap();
        f.select(&p, 0);
        f.edit.name = "Pi on the roof".into();
        f.save(&mut p).unwrap();
        assert_eq!(p.hosts.len(), 2);
        assert_eq!(p.hosts[0].label(), "Pi on the roof");
        assert_eq!(p.last, Some(0));
        f.delete(&mut p);
        assert_eq!(p.hosts.len(), 1);
        assert_eq!(f.selected, None);
        assert_eq!(p.hosts[0].name, "Shed");
    }

    #[test]
    fn connecting_saves_a_named_server_only() {
        let mut p = ClientPrefs::default();
        let mut f = HostForm::new(&p);
        f.edit = host("", "10.0.0.9");
        let h = f.connect(&mut p).unwrap();
        assert_eq!(h.addr, "10.0.0.9");
        assert!(p.hosts.is_empty(), "no name: used as typed");
        assert_eq!(h.label(), "10.0.0.9");
        f.edit.name = "Lab".into();
        f.connect(&mut p).unwrap();
        assert_eq!(p.hosts.len(), 1);
        // the list opens on it next time, through the file
        let dir = std::env::temp_dir().join(format!("shellsdr-client-{}", std::process::id()));
        let path = dir.join("client.toml");
        p.save(&path);
        let back = ClientPrefs::load(&path);
        assert_eq!(back, p);
        assert_eq!(HostForm::new(&back).edit.name, "Lab");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
