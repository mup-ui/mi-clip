use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Align, Color32, Layout, RichText, Sense, Ui};

use crate::apps::{AppWindow, MonitorInfo};
use crate::settings::{CaptureMode, Settings, TriggerMode};
use crate::state::{self, AppEvent, AppState, StatusInfo};
use crate::tray::{Tray, TrayMsg};

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    General,
    Capture,
    Audio,
    Hotkey,
    Sound,
    Apps,
    Clips,
    Advanced,
}

impl Pane {
    fn label(self) -> &'static str {
        match self {
            Pane::General => "General",
            Pane::Capture => "Capture",
            Pane::Audio => "Audio",
            Pane::Hotkey => "Hotkey",
            Pane::Sound => "Clip sound",
            Pane::Apps => "Apps",
            Pane::Clips => "Clips",
            Pane::Advanced => "Advanced",
        }
    }
    const ALL: [Pane; 8] = [
        Pane::General,
        Pane::Capture,
        Pane::Audio,
        Pane::Hotkey,
        Pane::Sound,
        Pane::Apps,
        Pane::Clips,
        Pane::Advanced,
    ];
}

#[derive(Clone)]
struct Toast {
    msg: String,
    path: Option<String>,
    err: bool,
    sticky: bool,
    /// (version, download url) for an update toast
    install: Option<(String, String)>,
    born: Instant,
}

pub struct MiclipApp {
    state: Arc<AppState>,
    events: Receiver<AppEvent>,
    tray: Option<Tray>,
    edit: Settings,
    dirty: bool,
    pane: Pane,
    toasts: Vec<Toast>,
    capturing_hotkey: bool,
    show_welcome: bool,
    mon_slot: ListSlot<Vec<MonitorInfo>>,
    win_slot: ListSlot<Vec<AppWindow>>,
    audio_slot: ListSlot<state::AudioDevices>,
    cached_status: StatusInfo,
    status_at: Instant,
    visible: bool,
    recents: Vec<PathBuf>,
    recents_scanned: Instant,
    theme_applied: String,
    motion_applied: bool,
    last_pause_text: String,
    new_app_audio: String,
    installing_update: bool,
    last_ctx: Option<egui::Context>,
}

/// one background-loaded list. every list loads on its own thread so one slow
/// or hanging source (monitors, windows, audio devices) can never starve the
/// others. empty results are retried a couple of times.
struct ListSlot<T: Clone> {
    data: Option<T>,
    rx: std::sync::mpsc::Receiver<T>,
    loading: bool,
    retries: u32,
    retry_at: Option<Instant>,
}

impl<T: Clone + Send + 'static> ListSlot<T> {
    fn new() -> Self {
        let (_, rx) = std::sync::mpsc::channel();
        Self {
            data: None,
            rx,
            loading: false,
            retries: 0,
            retry_at: None,
        }
    }

    fn request(&mut self, load: impl Fn() -> T + Send + 'static) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.retries = 0;
        self.retry_at = None;
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = rx;
        std::thread::spawn(move || {
            let _ = tx.send(load());
        });
    }

    fn poll(&mut self, load: impl Fn() -> T + Send + 'static, is_empty: impl Fn(&T) -> bool) {
        if let Ok(v) = self.rx.try_recv() {
            if is_empty(&v) && self.retries < 2 {
                self.retries += 1;
                self.retry_at = Some(Instant::now() + Duration::from_secs(3));
            } else {
                self.loading = false;
                self.retries = 0;
                self.retry_at = None;
                self.data = Some(v);
            }
        }
        if let Some(at) = self.retry_at {
            if Instant::now() >= at {
                self.retry_at = None;
                let (tx, rx) = std::sync::mpsc::channel();
                self.rx = rx;
                std::thread::spawn(move || {
                    let _ = tx.send(load());
                });
            }
        }
    }

    fn get(
        &mut self,
        load: impl Fn() -> T + Send + 'static + Clone,
        is_empty: impl Fn(&T) -> bool,
    ) -> Option<T> {
        if self.data.is_none() && !self.loading {
            self.request(load.clone());
        }
        self.poll(load, is_empty);
        self.data.clone()
    }
}

fn load_monitors() -> Vec<MonitorInfo> {
    let t = Instant::now();
    let m = crate::apps::monitors();
    crate::diag::log(&format!(
        "monitors loaded: {} in {}ms",
        m.len(),
        t.elapsed().as_millis()
    ));
    m
}

fn load_windows() -> Vec<AppWindow> {
    crate::apps::windows_list()
}

fn load_audio() -> state::AudioDevices {
    state::audio_devices()
}

impl MiclipApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        state: Arc<AppState>,
        events: Receiver<AppEvent>,
        tray: Option<Tray>,
        first_run: bool,
    ) -> Self {
        let settings = state.settings.lock().unwrap().clone();
        let reduce = settings.reduce_motion;
        let first_status = state::status(&state);
        let mut app = Self {
            state,
            events,
            tray,
            edit: settings,
            dirty: false,
            pane: Pane::General,
            toasts: Vec::new(),
            capturing_hotkey: false,
            show_welcome: first_run,
            mon_slot: ListSlot::new(),
            win_slot: ListSlot::new(),
            audio_slot: ListSlot::new(),
            cached_status: first_status,
            status_at: Instant::now(),
            visible: first_run,
            recents: Vec::new(),
            recents_scanned: Instant::now() - Duration::from_secs(60),
            theme_applied: String::new(),
            motion_applied: !reduce,
            last_pause_text: String::new(),
            new_app_audio: String::new(),
            installing_update: false,
            last_ctx: None,
        };
        app.apply_theme(cc.egui_ctx.clone());

        // check for updates once in the background, quietly
        if app.edit.check_updates {
            let st = app.state.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(15));
                match crate::update::check() {
                    Ok(Some(r)) => {
                        let _ = st.events.send(AppEvent::UpdateAvailable(r.version, r.page));
                    }
                    Ok(None) => {}
                    Err(e) => crate::diag::log(&format!("update check failed: {}", e)),
                }
            });
        }

        app
    }

    fn apply_theme(&mut self, ctx: egui::Context) {
        let dark = self.edit.theme != "light";
        let reduce = self.edit.reduce_motion;
        if self.theme_applied == self.edit.theme && self.motion_applied == !reduce {
            return;
        }
        #[allow(unused_mut)]
        let mut visuals = if dark {
            egui::Visuals::dark()
        } else {
            egui::Visuals::light()
        };
        // mac users expect soft corners and a calm accent, keep the sharp
        // flat look on windows and linux
        #[cfg(target_os = "macos")]
        {
            let r = egui::Rounding::same(6.0);
            visuals.window_rounding = r;
            visuals.menu_rounding = r;
            visuals.widgets.noninteractive.rounding = r;
            visuals.widgets.inactive.rounding = r;
            visuals.widgets.hovered.rounding = r;
            visuals.widgets.active.rounding = r;
            visuals.widgets.open.rounding = r;
            let accent = if dark {
                Color32::from_rgb(90, 150, 250)
            } else {
                Color32::from_rgb(30, 110, 240)
            };
            visuals.selection.bg_fill = accent;
            visuals.selection.stroke = egui::Stroke::new(1.0, accent);
            visuals.widgets.active.bg_fill = accent;
            visuals.widgets.hovered.bg_fill = accent.gamma_multiply(0.35);
        }
        ctx.set_visuals(visuals);
        ctx.style_mut(|style| {
            style.animation_time = if reduce { 0.0 } else { 0.12 };
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.interaction.selectable_labels = false;
        });
        self.theme_applied = self.edit.theme.clone();
        self.motion_applied = !reduce;
    }

    fn toast(&mut self, msg: impl Into<String>, path: Option<String>, err: bool) {
        self.toasts.push(Toast {
            msg: msg.into(),
            path,
            err,
            sticky: err,
            install: None,
            born: Instant::now(),
        });
    }

    fn sticky_toast(&mut self, msg: impl Into<String>, path: Option<String>) {
        self.toasts.push(Toast {
            msg: msg.into(),
            path,
            err: false,
            sticky: true,
            install: None,
            born: Instant::now(),
        });
    }

    fn update_toast(&mut self, version: &str, url: &str) {
        // windows and mac get a one click update, linux just gets the page
        let install = if cfg!(all(unix, not(target_os = "macos"))) {
            None
        } else {
            Some((version.to_string(), url.to_string()))
        };
        self.toasts.push(Toast {
            msg: format!("miclip {} is out, you have {}", version, crate::update::CURRENT),
            path: Some(url.to_string()),
            err: false,
            sticky: true,
            install,
            born: Instant::now(),
        });
    }

    fn start_update(&mut self, version: String, url: String) {
        if self.installing_update {
            return;
        }
        self.installing_update = true;
        self.toast(
            format!("Downloading miclip {}...", version),
            None,
            false,
        );
        let st = self.state.clone();
        std::thread::spawn(move || {
            let release = crate::update::Release {
                version,
                page: format!("https://github.com/{}/releases/latest", crate::update::REPO),
                asset_url: url,
                asset_name: String::new(),
            };
            match crate::update::download(&release) {
                Ok(path) => {
                    let _ = st.events.send(AppEvent::UpdateReady(path.to_string_lossy().into_owned()));
                }
                Err(e) => {
                    let _ = st.events.send(AppEvent::UpdateFailed(e));
                }
            }
        });
    }

    fn show_window(ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn poll_lists(&mut self) {
        self.mon_slot
            .poll(load_monitors, |v| v.is_empty());
        self.win_slot.poll(load_windows, |v| v.is_empty());
        self.audio_slot
            .poll(load_audio, |v| v.inputs.is_empty() && v.outputs.is_empty());
        // kick off the first load as early as possible
        if self.mon_slot.data.is_none() && !self.mon_slot.loading {
            self.mon_slot.request(load_monitors);
        }
        if self.win_slot.data.is_none() && !self.win_slot.loading {
            self.win_slot.request(load_windows);
        }
        if self.audio_slot.data.is_none() && !self.audio_slot.loading {
            self.audio_slot.request(load_audio);
        }
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        let Some(tray) = self.tray.as_ref() else {
            return;
        };
        let show_id = tray.show_id.clone();
        let clip_id = tray.clip_id.clone();
        let pause_id = tray.pause_id.clone();
        let quit_id = tray.quit_id.clone();
        while let Some(msg) = crate::tray::poll() {
            match msg {
                TrayMsg::LeftClick => {
                    self.visible = true;
                    Self::show_window(ctx);
                }
                TrayMsg::MenuId(id) => {
                    if id == show_id {
                        self.visible = true;
                        Self::show_window(ctx);
                    } else if id == clip_id {
                        self.clip_now();
                    } else if id == pause_id {
                        let enabled = {
                            let mut s = self.state.settings.lock().unwrap();
                            s.buffer_enabled = !s.buffer_enabled;
                            s.buffer_enabled
                        };
                        self.edit.buffer_enabled = enabled;
                        let mut s = self.state.settings.lock().unwrap().clone();
                        s.buffer_enabled = enabled;
                        let _ = crate::settings::save(&self.state.config_dir, &s);
                    } else if id == quit_id {
                        self.state
                            .quitting
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                }
            }
        }

        let paused = !self.state.settings.lock().unwrap().buffer_enabled;
        let want = if paused {
            "Resume buffer".to_string()
        } else {
            "Pause buffer".to_string()
        };
        if self.last_pause_text != want {
            if let Some(tray) = self.tray.as_ref() {
                tray.set_pause_text(&want);
            }
            self.last_pause_text = want;
        }
    }

    fn handle_events(&mut self) {
        while let Ok(ev) = self.events.try_recv() {
            match ev {
                AppEvent::ClipSaved(path) => {
                    self.toast("Clip saved", Some(path), false);
                }
                AppEvent::ClipFailed(err) => {
                    self.toast(err, None, true);
                }
                AppEvent::Foreground(fg) => {
                    if self.edit.notify_on_app_switch {
                        self.toast(format!("Focused app: {}", fg.app), None, false);
                    }
                }
                AppEvent::UpdateAvailable(version, url) => {
                    self.update_toast(&version, &url);
                }
                AppEvent::UpdateUpToDate => {
                    self.toast("You're on the latest version", None, false);
                }
                AppEvent::UpdateFailed(e) => {
                    self.installing_update = false;
                    self.toast(
                        format!("Update check failed: {}. Needs a direct connection to api.github.com.", e),
                        None,
                        true,
                    );
                }
                AppEvent::UpdateReady(path) => {
                    let p = std::path::PathBuf::from(&path);
                    match crate::update::run_installer(&p) {
                        Ok(()) => {
                            self.installing_update = false;
                            // the installer takes over from here
                            self.state
                                .quitting
                                .store(true, std::sync::atomic::Ordering::SeqCst);
                            if let Some(ctx) = self.last_ctx.clone() {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                        }
                        Err(e) => {
                            self.installing_update = false;
                            self.toast(format!("Could not start the update: {}", e), None, true);
                        }
                    }
                }
                AppEvent::PickedSaveDir(dir) => {
                    self.edit.save_dir = dir;
                    self.dirty = true;
                }
                AppEvent::PickedSoundFile(f) => {
                    self.edit.sound_path = f;
                    self.dirty = true;
                }
                AppEvent::PickedAppExes(names) => {
                    for n in names {
                        if !self.edit.app_audio_processes.contains(&n) {
                            self.edit.app_audio_processes.push(n);
                        }
                    }
                    self.dirty = true;
                }
            }
        }
    }

    fn handle_hotkey_capture(&mut self, ctx: &egui::Context) {
        if !self.capturing_hotkey {
            return;
        }
        let events: Vec<egui::Event> = ctx.input(|i| i.raw.events.clone());
        for ev in events {
            match ev {
                egui::Event::Key {
                    key,
                    physical_key: _,
                    modifiers,
                    pressed: true,
                    repeat: false,
                } => {
                    if key == egui::Key::Escape {
                        self.capturing_hotkey = false;
                        continue;
                    }
                    if let Some(tok) = key_token(key) {
                        let mut spec = String::new();
                        if modifiers.ctrl {
                            spec.push_str("Ctrl+");
                        }
                        if modifiers.shift {
                            spec.push_str("Shift+");
                        }
                        if modifiers.alt {
                            spec.push_str("Alt+");
                        }
                        spec.push_str(&tok);
                        self.edit.hotkey = spec;
                        self.capturing_hotkey = false;
                        self.dirty = true;
                    }
                }
                egui::Event::Text(t) => {
                    let c = t.chars().next();
                    if let Some(c) = c {
                        if c.is_ascii_digit() {
                            self.edit.hotkey = format!("Digit{}", c);
                            self.capturing_hotkey = false;
                            self.dirty = true;
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn scan_recents(&mut self) {
        if self.pane != Pane::Clips
            || self.recents_scanned.elapsed() < Duration::from_secs(2)
        {
            return;
        }
        self.recents_scanned = Instant::now();
        self.recents = scan_recents(&self.edit.save_dir);
    }

    fn clip_now(&mut self) {
        let st = self.state.clone();
        let dur = self.edit.buffer_secs as f64;
        std::thread::spawn(move || {
            if let Err(e) = state::perform_clip(&st, dur) {
                if e != "still saving the previous clip" {
                    let _ = st.events.send(AppEvent::ClipFailed(e));
                }
            }
        });
    }

    fn save(&mut self) {
        if let Err(e) = state::apply_settings(&self.state, self.edit.clone()) {
            self.toast(e, None, true);
            return;
        }
        if self.edit.autostart != crate::autostart::is_enabled() {
            if let Err(e) = crate::autostart::set(self.edit.autostart) {
                self.edit.autostart = !self.edit.autostart;
                self.toast(format!("autostart: {}", e), None, true);
            }
        }
        self.dirty = false;
        self.toast("Settings saved", None, false);
    }
}

fn scan_recents(dir: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<(PathBuf, std::time::SystemTime)> = rd
        .flatten()
        .filter(|e| e.path().is_file())
        .filter(|e| {
            matches!(
                e.path().extension().and_then(|x| x.to_str()),
                Some("mp4") | Some("mkv") | Some("mov") | Some("webm")
            )
        })
        .filter_map(|e| {
            let mtime = e.metadata().ok()?.modified().ok()?;
            Some((e.path(), mtime))
        })
        .collect();
    files.sort_by(|a, b| b.1.cmp(&a.1));
    files.into_iter().take(12).map(|(p, _)| p).collect()
}

fn key_token(key: egui::Key) -> Option<String> {
    use egui::Key as K;
    let s = match key {
        K::A => "KeyA",
        K::B => "KeyB",
        K::C => "KeyC",
        K::D => "KeyD",
        K::E => "KeyE",
        K::F => "KeyF",
        K::G => "KeyG",
        K::H => "KeyH",
        K::I => "KeyI",
        K::J => "KeyJ",
        K::K => "KeyK",
        K::L => "KeyL",
        K::M => "KeyM",
        K::N => "KeyN",
        K::O => "KeyO",
        K::P => "KeyP",
        K::Q => "KeyQ",
        K::R => "KeyR",
        K::S => "KeyS",
        K::T => "KeyT",
        K::U => "KeyU",
        K::V => "KeyV",
        K::W => "KeyW",
        K::X => "KeyX",
        K::Y => "KeyY",
        K::Z => "KeyZ",
        K::F1 => "F1",
        K::F2 => "F2",
        K::F3 => "F3",
        K::F4 => "F4",
        K::F5 => "F5",
        K::F6 => "F6",
        K::F7 => "F7",
        K::F8 => "F8",
        K::F9 => "F9",
        K::F10 => "F10",
        K::F11 => "F11",
        K::F12 => "F12",
        K::F13 => "F13",
        K::F14 => "F14",
        K::F15 => "F15",
        K::F16 => "F16",
        K::F17 => "F17",
        K::F18 => "F18",
        K::F19 => "F19",
        K::F20 => "F20",
        K::Space => "Space",
        K::ArrowUp => "ArrowUp",
        K::ArrowDown => "ArrowDown",
        K::ArrowLeft => "ArrowLeft",
        K::ArrowRight => "ArrowRight",
        _ => return None,
    };
    Some(s.to_string())
}

fn pretty_hotkey(spec: &str) -> String {
    spec.split('+')
        .map(|t| {
            if let Some(c) = t.strip_prefix("Key") {
                c.to_string()
            } else if let Some(c) = t.strip_prefix("Digit") {
                c.to_string()
            } else {
                t.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" + ")
        .to_uppercase()
}

fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_min_width(ui.available_width());
        ui.label(label);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            add(ui);
        });
    });
}

fn dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

impl eframe::App for MiclipApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.last_ctx = Some(ctx.clone());
        self.apply_theme(ctx.clone());
        self.poll_lists();
        self.handle_tray(ctx);
        self.handle_events();
        self.handle_hotkey_capture(ctx);

        let quitting = self
            .state
            .quitting
            .load(std::sync::atomic::Ordering::SeqCst);
        if ctx.input(|i| i.viewport().close_requested()) {
            if quitting {
                return;
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            self.visible = false;
            diag_log("window hidden to tray");
        }

        // status is only shown in the topbar, no reason to grab it every frame
        if self.visible && self.status_at.elapsed() >= Duration::from_secs(1) {
            self.status_at = Instant::now();
            self.cached_status = state::status(&self.state);
        }

        self.scan_recents();

        egui::TopBottomPanel::top("topbar").show(ctx, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("miclip").strong().size(15.0));
                ui.separator();
                let st = self.cached_status.clone();
                let (color, text) = if !st.ffmpeg_found {
                    (Color32::from_rgb(229, 72, 77), "ffmpeg not found".to_string())
                } else if let Some(e) = &st.error {
                    (Color32::from_rgb(229, 72, 77), e.clone())
                } else if !st.buffering {
                    (Color32::from_rgb(230, 162, 60), "buffer paused".to_string())
                } else {
                    (
                        Color32::from_rgb(48, 164, 108),
                        format!(
                            "ready, {}s buffered | {}",
                            st.available_secs as i32,
                            if st.current_app.is_empty() {
                                "no app focused"
                            } else {
                                &st.current_app
                            }
                        ),
                    )
                };
                dot(ui, color);
                ui.label(RichText::new(text).weak());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(self.dirty, egui::Button::new("Save"))
                        .clicked()
                    {
                        self.save();
                    }
                });
            });
            ui.add_space(6.0);
        });

        if self.show_welcome {
            self.welcome_ui(ctx);
        } else {
            egui::SidePanel::left("nav")
                .exact_width(150.0)
                .resizable(false)
                .show(ctx, |ui| {
                    ui.add_space(8.0);
                    for pane in Pane::ALL {
                        if ui
                            .selectable_label(self.pane == pane, pane.label())
                            .clicked()
                        {
                            self.pane = pane;
                        }
                    }
                });

            egui::CentralPanel::default().show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| match self.pane {
                    Pane::General => self.general_ui(ui),
                    Pane::Capture => self.capture_ui(ui),
                    Pane::Audio => self.audio_ui(ui),
                    Pane::Hotkey => self.hotkey_ui(ui),
                    Pane::Sound => self.sound_ui(ui),
                    Pane::Apps => self.apps_ui(ui),
                    Pane::Clips => self.clips_ui(ui),
                    Pane::Advanced => self.advanced_ui(ui),
                });
            });
        }

        self.toasts_ui(ctx);
        if self.visible {
            ctx.request_repaint_after(Duration::from_millis(500));
        } else {
            // window is in the tray, no reason to wake up this often
            ctx.request_repaint_after(Duration::from_millis(2000));
        }
    }
}

fn diag_log(msg: &str) {
    crate::diag::log(msg);
}


fn truncate(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}...", s.chars().take(n).collect::<String>())
    }
}

fn section(ui: &mut Ui, title: &str) {
    ui.add_space(6.0);
    ui.label(RichText::new(title).strong().small());
    ui.separator();
}

impl MiclipApp {
    fn welcome_ui(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(60.0);
                ui.heading(RichText::new("miclip").strong().size(28.0));
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Replay clipping that stays out of your way.").weak(),
                );
                ui.add_space(24.0);
                ui.set_max_width(420.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("1. It is already recording.").strong());
                    ui.label(
                        RichText::new("miclip keeps a rolling buffer of your screen in the background.").weak(),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!(
                            "2. Press {} to save a clip of the last {} seconds.",
                            pretty_hotkey(&self.edit.hotkey),
                            self.edit.buffer_secs
                        ))
                        .strong(),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("3. Tune everything later in these settings. miclip lives in your tray.")
                            .strong(),
                    );
                });
                ui.add_space(28.0);
                if ui
                    .add(egui::Button::new(RichText::new("Start clipping").strong()))
                    .clicked()
                {
                    self.show_welcome = false;
                    self.edit.first_run_done = true;
                    let mut s = self.edit.clone();
                    s.first_run_done = true;
                    if let Err(e) = crate::settings::save(&self.state.config_dir, &s) {
                        self.toast(e, None, true);
                    }
                    *self.state.settings.lock().unwrap() = s;
                }
            });
        });
    }

    fn general_ui(&mut self, ui: &mut Ui) {
        section(ui, "Clips");
        row(ui, "Clip length (seconds before the press)", |ui| {
            ui.add(
                egui::DragValue::new(&mut self.edit.buffer_secs)
                    .range(5..=600)
                    .speed(1),
            );
        });
        row(ui, "Max clip length (hold mode)", |ui| {
            ui.add(
                egui::DragValue::new(&mut self.edit.max_clip_secs)
                    .range(30..=1800)
                    .speed(1),
            );
        });
        row(ui, "Replay buffer", |ui| {
            let on = self.edit.buffer_enabled;
            if ui
                .button(if on { "Recording" } else { "Paused" })
                .clicked()
            {
                self.edit.buffer_enabled = !on;
                self.dirty = true;
            }
        });
        section(ui, "Storage");
        row(ui, "Save clips to", |ui| {
            if ui.button("Browse").clicked() {
                // on mac the dialog has to run on the main thread, everywhere
                // else it runs on its own thread (with com initialized) so the
                // window never freezes
                #[cfg(target_os = "macos")]
                {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.edit.save_dir = dir.to_string_lossy().into_owned();
                        self.dirty = true;
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let tx = self.state.events.clone();
                    std::thread::spawn(move || {
                        crate::apps::init_com_sta();
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            let _ = tx.send(AppEvent::PickedSaveDir(
                                dir.to_string_lossy().into_owned(),
                            ));
                        }
                    });
                }
            }
            if ui.button("Open").clicked() {
                let dir = std::path::PathBuf::from(&self.edit.save_dir);
                std::thread::spawn(move || {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = open::that(&dir);
                });
            }
        });
        row(ui, "", |ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.edit.save_dir)
                        .desired_width(380.0),
                )
                .changed()
            {
                self.dirty = true;
            }
        });
        row(ui, "File name pattern", |ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.edit.filename_pattern)
                        .desired_width(220.0),
                )
                .changed()
            {
                self.dirty = true;
            }
        });
        ui.label(
            RichText::new("Placeholders: {date} {time} {app}").weak().small(),
        );
        section(ui, "Startup");
        row(ui, "Start with Windows", |ui| {
            if ui.checkbox(&mut self.edit.autostart, "").changed() {
                self.dirty = true;
            }
        });
    }

    fn capture_ui(&mut self, ui: &mut Ui) {
        let monitors = self.monitors();
        let windows = self.windows();
        section(ui, "Choose what to record");
        ui.label(
            RichText::new("Pick a monitor or a window, like a screen share picker.")
                .weak()
                .small(),
        );
        ui.add_space(4.0);

        ui.horizontal_wrapped(|ui| {
            for m in &monitors {
                let selected = self.edit.capture_mode == CaptureMode::Monitor
                    && self.edit.monitor_index == m.index;
                let name = if m.is_primary {
                    format!("{} (primary)", m.name)
                } else {
                    m.name.clone()
                };
                let label = format!("{}\n{} x {}", name, m.width, m.height);
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).small())
                            .selected(selected)
                            .min_size(egui::vec2(150.0, 52.0)),
                    )
                    .clicked()
                {
                    self.edit.capture_mode = CaptureMode::Monitor;
                    self.edit.monitor_index = m.index;
                    self.dirty = true;
                }
            }
            if monitors.is_empty() {
                ui.label(RichText::new("looking for monitors...").weak());
            }
        });

        ui.add_space(8.0);
        ui.label(RichText::new("Or a single window:").weak().small());
        ui.horizontal_wrapped(|ui| {
            let focused_selected = self.edit.capture_mode == CaptureMode::FocusedApp;
            if ui
                .add(
                    egui::Button::new(
                        RichText::new("Focused app\nwhatever is on top").small(),
                    )
                    .selected(focused_selected)
                    .min_size(egui::vec2(170.0, 52.0)),
                )
                .clicked()
            {
                self.edit.capture_mode = CaptureMode::FocusedApp;
                self.dirty = true;
            }
            for w in windows.iter().take(60) {
                let selected = self.edit.capture_mode == CaptureMode::SpecificWindow
                    && self.edit.specific_window_title == w.title;
                let label = format!("{}\n{}", w.app, truncate(&w.title, 24));
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).small())
                            .selected(selected)
                            .min_size(egui::vec2(170.0, 52.0)),
                    )
                    .clicked()
                {
                    self.edit.capture_mode = CaptureMode::SpecificWindow;
                    self.edit.specific_window_title = w.title.clone();
                    self.dirty = true;
                }
            }
            if windows.is_empty() {
                ui.label(RichText::new("looking for windows...").weak());
            }
        });
        ui.add_space(6.0);
        ui.label(
            RichText::new("Window capture needs Windows. On macOS the focused app clips its monitor.")
                .weak()
                .small(),
        );

        section(ui, "Video quality");
        row(ui, "Frame rate", |ui| {
            egui::ComboBox::from_id_salt("fps")
                .selected_text(format!("{} fps", self.edit.fps))
                .show_ui(ui, |ui| {
                    ui.set_min_width(80.0);
                    for f in [15u32, 24, 30, 60] {
                        ui.selectable_value(&mut self.edit.fps, f, format!("{} fps", f));
                    }
                });
        });
        let crf_label = {
            let v = self.edit.crf;
            let label = if v <= 18 {
                "high"
            } else if v <= 23 {
                "balanced"
            } else if v <= 28 {
                "small files"
            } else {
                "lowest"
            };
            format!("{} ({})", v, label)
        };
        row(ui, "Quality (higher is better, bigger files)", |ui| {
            ui.add(egui::Slider::new(&mut self.edit.crf, 14..=34));
            ui.label(RichText::new(crf_label).weak().small());
        });
        row(ui, "Resolution", |ui| {
            egui::ComboBox::from_id_salt("scale")
                .selected_text(if self.edit.scale_percent == 100 {
                    "Native".to_string()
                } else {
                    format!("{}%", self.edit.scale_percent)
                })
                .show_ui(ui, |ui| {
                    ui.set_min_width(80.0);
                    for s in [100u32, 75, 50] {
                        ui.selectable_value(&mut self.edit.scale_percent, s, scale_text(s));
                    }
                });
        });
        row(ui, "Record mouse cursor", |ui| {
            if ui.checkbox(&mut self.edit.draw_mouse, "").changed() {
                self.dirty = true;
            }
        });
        row(ui, "Hardware encoding (uses your GPU encoder)", |ui| {
            if ui.checkbox(&mut self.edit.hardware_encode, "").changed() {
                self.dirty = true;
            }
        });
    }

    fn audio_ui(&mut self, ui: &mut Ui) {
        let audio = self.audio();
        let windows = self.windows();
        section(ui, "Sources");
        row(ui, "", |ui| {
            if ui.button("Refresh devices").clicked() {
                self.audio_slot.data = None;
                self.audio_slot.request(load_audio);
            }
            if self.audio_slot.loading {
                ui.label(RichText::new("scanning devices...").weak().small());
            }
        });
        row(ui, "System sound", |ui| {
            if ui.checkbox(&mut self.edit.system_audio, "").changed() {
                self.dirty = true;
            }
        });
        if self.edit.system_audio {
            row(ui, "System audio source", |ui| {
                egui::ComboBox::from_id_salt("sys-device")
                    .selected_text(device_label(
                        &self.edit.system_device,
                        self.edit.system_device.is_empty(),
                    ))
                    .show_ui(ui, |ui| {
                        let opts = if audio.platform == "windows" {
                            &audio.outputs
                        } else {
                            &audio.inputs
                        };
                        ui.selectable_value(&mut self.edit.system_device, String::new(), "Default");
                        for n in opts {
                            ui.selectable_value(&mut self.edit.system_device, n.clone(), n.clone());
                        }
                    });
            });
            if audio.platform == "macos" {
                ui.label(
                    RichText::new("On macOS, system sound needs a loopback device like BlackHole.")
                        .weak()
                        .small(),
                );
            }
        }
        row(ui, "Microphone", |ui| {
            if ui.checkbox(&mut self.edit.mic_audio, "").changed() {
                self.dirty = true;
            }
        });
        if self.edit.mic_audio {
            row(ui, "Microphone source", |ui| {
                egui::ComboBox::from_id_salt("mic-device")
                    .selected_text(device_label(
                        &self.edit.mic_device,
                        self.edit.mic_device.is_empty(),
                    ))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.edit.mic_device, String::new(), "Default");
                        for n in &audio.inputs {
                            ui.selectable_value(&mut self.edit.mic_device, n.clone(), n.clone());
                        }
                    });
            });
        }
        if state::platform_name() == "linux" {
            ui.label(
                RichText::new("System sound on Linux is captured from the pulse/pipewire monitor of your default output, so keep pactl installed. Mic recording works out of the box.")
                    .weak()
                    .small(),
            );
            ui.add_space(6.0);
        }
        if state::platform_name() != "windows" {
            return;
        }
        section(ui, "App audio (Windows)");
        ui.label(
            RichText::new("Record sound from only these apps instead of the whole system. Tick them from the list, no typing needed.")
                .weak()
                .small(),
        );
        let mut running: Vec<String> = windows.iter().map(|w| w.app.clone()).collect();
        for p in &self.edit.app_audio_processes {
            if !running.contains(p) {
                running.push(p.clone());
            }
        }
        running.sort_by_key(|n| n.to_lowercase());
        running.dedup();
        egui::ScrollArea::vertical()
            .id_salt("app-audio-list")
            .max_height(150.0)
            .show(ui, |ui| {
                if running.is_empty() {
                    ui.label(RichText::new("No running apps found yet.").weak().small());
                }
                for name in &running {
                    if name.is_empty() {
                        continue;
                    }
                    let mut on = self.edit.app_audio_processes.contains(name);
                    if ui.checkbox(&mut on, name).changed() {
                        if on {
                            self.edit.app_audio_processes.push(name.clone());
                        } else {
                            self.edit.app_audio_processes.retain(|p| p != name);
                        }
                        self.dirty = true;
                    }
                }
            });
        row(ui, "Add by name", |ui| {
            let add = ui
                .add(
                    egui::TextEdit::singleline(&mut self.new_app_audio)
                        .hint_text("process name")
                        .desired_width(140.0),
                )
                .lost_focus()
                && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let add = add
                || (ui.button("Add").clicked() && !self.new_app_audio.trim().is_empty());
            if add && !self.new_app_audio.trim().is_empty() {
                let n = self.new_app_audio.trim().to_string();
                if !self.edit.app_audio_processes.contains(&n) {
                    self.edit.app_audio_processes.push(n);
                    self.dirty = true;
                }
                self.new_app_audio.clear();
            }
        });
        row(ui, "", |ui| {
            if ui.button("Browse exe files...").clicked() {
                let tx = self.state.events.clone();
                std::thread::spawn(move || {
                    crate::apps::init_com_sta();
                    if let Some(files) = rfd::FileDialog::new()
                        .add_filter("Programs", &["exe"])
                        .pick_files()
                    {
                        let mut names = Vec::new();
                        for f in files {
                            if let Some(stem) = f.file_stem() {
                                names.push(stem.to_string_lossy().into_owned());
                            }
                        }
                        if !names.is_empty() {
                            let _ = tx.send(AppEvent::PickedAppExes(names));
                        }
                    }
                });
            }
            ui.label(
                RichText::new("Pick one or more programs, multi select works")
                    .weak()
                    .small(),
            );
        });
        section(ui, "Encoding");
        row(ui, "Audio bitrate", |ui| {
            egui::ComboBox::from_id_salt("a-bitrate")
                .selected_text(format!("{} kbps", self.edit.audio_bitrate_kbps))
                .show_ui(ui, |ui| {
                    ui.set_min_width(90.0);
                    for b in [96u32, 128, 192, 320] {
                        ui.selectable_value(
                            &mut self.edit.audio_bitrate_kbps,
                            b,
                            format!("{} kbps", b),
                        );
                    }
                });
        });
        row(ui, "Separate mic track", |ui| {
            if ui.checkbox(&mut self.edit.separate_audio_tracks, "").changed() {
                self.dirty = true;
            }
        });
        ui.label(
            RichText::new("Keeps mic and system sound on two tracks instead of mixed into one.")
                .weak()
                .small(),
        );
    }

    fn hotkey_ui(&mut self, ui: &mut Ui) {
        section(ui, "Trigger");
        row(ui, "Clip hotkey", |ui| {
            let label = if self.capturing_hotkey {
                "press keys...".to_string()
            } else {
                pretty_hotkey(&self.edit.hotkey)
            };
            if ui
                .add(egui::Button::new(RichText::new(label).strong()))
                .clicked()
            {
                self.capturing_hotkey = !self.capturing_hotkey;
            }
        });
        ui.label(
            RichText::new("Click, then press any key combo. Esc cancels.")
                .weak()
                .small(),
        );
        row(ui, "Trigger mode", |ui| {
            egui::ComboBox::from_id_salt("trigger")
                .selected_text(match self.edit.trigger_mode {
                    TriggerMode::Tap => "Tap to clip",
                    TriggerMode::Hold => "Hold to clip",
                })
                .show_ui(ui, |ui| {
                    ui.set_min_width(120.0);
                    ui.selectable_value(
                        &mut self.edit.trigger_mode,
                        TriggerMode::Tap,
                        "Tap to clip",
                    );
                    ui.selectable_value(
                        &mut self.edit.trigger_mode,
                        TriggerMode::Hold,
                        "Hold to clip",
                    );
                });
        });
        ui.label(
            RichText::new("In hold mode a quick tap still clips the last N seconds. Holding adds extra time.")
                .weak()
                .small(),
        );
        section(ui, "Test");
        row(ui, "Try it now", |ui| {
            if ui.button("Clip now").clicked() {
                self.clip_now();
            }
        });
    }

    fn sound_ui(&mut self, ui: &mut Ui) {
        section(ui, "Clip sound");
        row(ui, "Play sound on clip", |ui| {
            if ui.checkbox(&mut self.edit.sound_enabled, "").changed() {
                self.dirty = true;
            }
        });
        row(ui, "Volume", |ui| {
            ui.add(
                egui::Slider::new(&mut self.edit.sound_volume, 0.0..=1.0)
                    .custom_formatter(|v, _| format!("{}%", (v * 100.0) as i32)),
            );
        });
        row(ui, "Sound file", |ui| {
            if ui.button("Browse").clicked() {
                #[cfg(target_os = "macos")]
                {
                    if let Some(f) = rfd::FileDialog::new()
                        .add_filter("Audio", &["wav", "mp3", "ogg", "flac"])
                        .pick_file()
                    {
                        self.edit.sound_path = f.to_string_lossy().into_owned();
                        self.dirty = true;
                    }
                }
                #[cfg(not(target_os = "macos"))]
                {
                    let tx = self.state.events.clone();
                    std::thread::spawn(move || {
                        crate::apps::init_com_sta();
                        if let Some(f) = rfd::FileDialog::new()
                            .add_filter("Audio", &["wav", "mp3", "ogg", "flac"])
                            .pick_file()
                        {
                            let _ = tx.send(AppEvent::PickedSoundFile(
                                f.to_string_lossy().into_owned(),
                            ));
                        }
                    });
                }
            }
        });
        row(ui, "", |ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.edit.sound_path)
                        .hint_text("empty = built-in chime")
                        .desired_width(300.0),
                )
                .changed()
            {
                self.dirty = true;
            }
        });
        row(ui, "Preview", |ui| {
            if ui.button("Play").clicked() {
                let res = crate::sound::play(
                    if self.edit.sound_path.is_empty() {
                        None
                    } else {
                        Some(&self.edit.sound_path)
                    },
                    self.edit.sound_volume,
                );
                if let Err(e) = res {
                    self.toast(e, None, true);
                }
            }
        });
    }

    fn apps_ui(&mut self, ui: &mut Ui) {
        let windows = self.windows();
        section(ui, "Watched apps");
        ui.label(
            RichText::new("Tick an app to focus the clip on its window while you are using it.")
                .weak()
                .small(),
        );
        ui.add_space(4.0);
        if !windows.is_empty() {
            let mut seen = std::collections::HashSet::new();
            egui::ScrollArea::vertical()
                .id_salt("watch-list")
                .max_height(280.0)
                .show(ui, |ui| {
                    for w in &windows {
                        let key = w.app.to_lowercase();
                        if w.app.is_empty() || !seen.insert(key.clone()) {
                            continue;
                        }
                        let watched = self
                            .edit
                            .watched_apps
                            .iter()
                            .position(|a| a.name.to_lowercase() == key);
                        let mut checked = watched
                            .map(|i| self.edit.watched_apps[i].focus_capture)
                            .unwrap_or(false);
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut checked, "").changed() {
                                if let Some(i) = watched {
                                    self.edit.watched_apps[i].focus_capture = checked;
                                } else if checked {
                                    self.edit.watched_apps.push(
                                        crate::settings::WatchedApp::new(&w.app, true),
                                    );
                                }
                                self.dirty = true;
                            }
                            ui.label(RichText::new(&w.app).strong());
                            ui.label(
                                RichText::new(&w.title).weak().small(),
                            );
                        });
                    }
                });
        } else {
            ui.label(RichText::new("Loading apps...").weak());
        }
        if ui.button("Refresh list").clicked() {
            self.win_slot.data = None;
            self.win_slot.request(load_windows);
        }
        ui.add_space(6.0);
        if ui.checkbox(&mut self.edit.notify_on_app_switch, "").changed() {
            self.dirty = true;
        }
        ui.label(
            RichText::new("Notify when the focused app changes").weak().small(),
        );
    }

    fn clips_ui(&mut self, ui: &mut Ui) {
        section(ui, "Recent clips");
        if self.recents.is_empty() {
            ui.label(
                RichText::new("No clips yet. Press your hotkey to save one.")
                    .weak(),
            );
        } else {
            let recents = self.recents.clone();
            for path in recents {
                ui.horizontal(|ui| {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    ui.label(name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Open").clicked() {
                            let p = path.clone();
                            std::thread::spawn(move || {
                                let _ = open::that(p);
                            });
                        }
                        if ui.small_button("Folder").clicked() {
                            if let Some(dir) = path.parent().map(|d| d.to_path_buf()) {
                                let _ = open::that(dir);
                            }
                        }
                    });
                });
            }
        }
        section(ui, "Folder");
        row(ui, "Clips are saved to", |ui| {
            if ui.button("Open folder").clicked() {
                let dir = std::path::PathBuf::from(&self.edit.save_dir);
                std::thread::spawn(move || {
                    let _ = std::fs::create_dir_all(&dir);
                    let _ = open::that(&dir);
                });
            }
        });
        ui.label(
            RichText::new("If a clip fails to save and Windows mentions controlled folder access: open Windows Security > Virus & threat protection > Ransomware protection > Controlled folder access and allow miclip or ffmpeg. Windows blocks unknown apps from writing to folders like Videos by default.")
                .weak()
                .small(),
        );
    }

    fn advanced_ui(&mut self, ui: &mut Ui) {
        section(ui, "Appearance");
        row(ui, "Theme", |ui| {
            if ui
                .selectable_label(self.edit.theme != "light", "Dark")
                .clicked()
            {
                self.edit.theme = "dark".into();
                self.dirty = true;
            }
            if ui
                .selectable_label(self.edit.theme == "light", "Light")
                .clicked()
            {
                self.edit.theme = "light".into();
                self.dirty = true;
            }
        });
        row(ui, "Reduce animations", |ui| {
            if ui.checkbox(&mut self.edit.reduce_motion, "").changed() {
                self.dirty = true;
            }
        });
        section(ui, "Recording");
        row(ui, "Frame-exact clips", |ui| {
            if ui.checkbox(&mut self.edit.precise_trim, "").changed() {
                self.dirty = true;
            }
        });
        ui.label(
            RichText::new("Re-encodes the clip so the length is exact. Off is instant but can be off by a second.")
                .weak()
                .small(),
        );
        row(ui, "Segment length", |ui| {
            ui.add(
                egui::DragValue::new(&mut self.edit.segment_secs)
                    .range(1..=10)
                    .speed(1),
            );
        });
        section(ui, "Updates");
        row(ui, "Check automatically", |ui| {
            if ui.checkbox(&mut self.edit.check_updates, "").changed() {
                self.dirty = true;
            }
        });
        row(ui, "Current version", |ui| {
            ui.label(crate::update::CURRENT);
            if ui.button("Check for updates").clicked() {
                self.toast("Checking...", None, false);
                let st = self.state.clone();
                std::thread::spawn(move || match crate::update::check() {
                    Ok(Some(r)) => {
                        let _ = st.events.send(AppEvent::UpdateAvailable(r.version, r.page));
                    }
                    Ok(None) => {
                        let _ = st.events.send(AppEvent::UpdateUpToDate);
                    }
                    Err(e) => {
                        let _ = st.events.send(AppEvent::UpdateFailed(e));
                    }
                });
            }
        });
        section(ui, "ffmpeg");
        row(ui, "ffmpeg path", |ui| {
            if ui
                .add(
                    egui::TextEdit::singleline(&mut self.edit.ffmpeg_path)
                        .hint_text("empty = bundled or PATH")
                        .desired_width(300.0),
                )
                .changed()
            {
                self.dirty = true;
            }
        });
        let st = self.cached_status.clone();
        if !st.ffmpeg_found {
            ui.label(
                RichText::new("ffmpeg was not found. Bundle it with a release build or install ffmpeg.")
                    .weak()
                    .small(),
            );
        }
    }

    fn monitors(&mut self) -> Vec<MonitorInfo> {
        self.mon_slot
            .get(load_monitors, |v| v.is_empty())
            .unwrap_or_default()
    }

    fn windows(&mut self) -> Vec<AppWindow> {
        self.win_slot.get(load_windows, |v| v.is_empty()).unwrap_or_default()
    }

    fn audio(&mut self) -> state::AudioDevices {
        self.audio_slot.get(load_audio, |v| {
            v.inputs.is_empty() && v.outputs.is_empty()
        }).unwrap_or(state::AudioDevices {
            inputs: Vec::new(),
            outputs: Vec::new(),
            platform: state::platform_name(),
        })
    }

    fn toasts_ui(&mut self, ctx: &egui::Context) {
        self.toasts
            .retain(|t| t.sticky || t.born.elapsed() < Duration::from_secs(4));
        if self.toasts.is_empty() {
            return;
        }
        let mut open_url: Option<String> = None;
        let mut install: Option<(String, String)> = None;
        let mut dismiss: Option<usize> = None;
        egui::Area::new(egui::Id::new("toasts"))
            .anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -12.0])
            .show(ctx, |ui| {
                let toasts: Vec<Toast> = self.toasts.clone();
                for (i, t) in toasts.iter().enumerate() {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_min_width(200.0);
                        ui.label(if t.err {
                            RichText::new(&t.msg).color(Color32::from_rgb(229, 72, 77))
                        } else {
                            RichText::new(&t.msg)
                        });
                        if let Some(p) = &t.path {
                            ui.label(RichText::new(p).weak().small());
                        }
                        if t.sticky {
                            ui.horizontal(|ui| {
                                if let Some((v, u)) = &t.install {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new("Install update").strong(),
                                            ),
                                        )
                                        .clicked()
                                    {
                                        install = Some((v.clone(), u.clone()));
                                    }
                                }
                                if t.path.is_some() && ui.small_button("Open page").clicked() {
                                    open_url = t.path.clone();
                                }
                                if ui.small_button("Dismiss").clicked() {
                                    dismiss = Some(i);
                                }
                            });
                        }
                    });
                }
            });
        if let Some((v, u)) = install {
            self.start_update(v, u);
        }
        if let Some(u) = open_url {
            std::thread::spawn(move || {
                let _ = open::that(u);
            });
        }
        if let Some(i) = dismiss {
            if i < self.toasts.len() {
                self.toasts.remove(i);
            }
        }
    }
}

fn device_label(device: &str, empty: bool) -> String {
    if empty {
        return "Default".to_string();
    }
    device.to_string()
}

fn scale_text(s: u32) -> String {
    if s == 100 {
        "Native".to_string()
    } else {
        format!("{}%", s)
    }
}
