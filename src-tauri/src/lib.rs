mod apps;
mod audio;
mod diag;
mod ffmpeg;
mod hotkey;
mod recorder;
mod settings;
mod sound;
#[cfg(windows)]
mod windows_audio;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use apps::AppWindow;
use audio::AudioEngine;
use recorder::Recorder;
use settings::{CaptureMode, Settings};

pub struct AppState {
    pub settings: Arc<Mutex<Settings>>,
    pub recorder: Arc<Mutex<Recorder>>,
    pub audio: Arc<Mutex<AudioEngine>>,
    pub hotkey: Mutex<Option<hotkey::HotkeyHandle>>,
    pub fg: Arc<Mutex<Option<AppWindow>>>,
    pub ffmpeg: Mutex<Option<PathBuf>>,
    pub config_dir: PathBuf,
    pub resource_dir: Option<PathBuf>,
    pub last_clip: Mutex<Option<String>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct StatusInfo {
    pub buffering: bool,
    pub available_secs: f64,
    pub error: Option<String>,
    pub ffmpeg_found: bool,
    pub platform: String,
    pub current_app: String,
    pub hotkey: String,
    pub buffer_secs: u32,
    pub trigger_mode: String,
    pub last_clip: Option<String>,
}

fn desired_target(settings: &Settings, fg: &Option<AppWindow>) -> ffmpeg::CaptureTarget {
    if let Some(fg) = fg {
        if let Some(rule) = apps::find_watch_rule(settings, &fg.app) {
            if rule.focus_capture {
                #[cfg(windows)]
                return ffmpeg::CaptureTarget::Window {
                    title: fg.title.clone(),
                };
                #[cfg(not(windows))]
                return ffmpeg::CaptureTarget::Monitor {
                    index: fg.monitor_index,
                };
            }
        }
    }
    match settings.capture_mode {
        CaptureMode::Monitor => ffmpeg::CaptureTarget::Monitor {
            index: settings.monitor_index,
        },
        CaptureMode::SpecificWindow => ffmpeg::CaptureTarget::Window {
            title: settings.specific_window_title.clone(),
        },
        CaptureMode::FocusedApp => match fg {
            Some(fg) => {
                #[cfg(windows)]
                return ffmpeg::CaptureTarget::Window {
                    title: fg.title.clone(),
                };
                #[cfg(not(windows))]
                return ffmpeg::CaptureTarget::Monitor {
                    index: fg.monitor_index,
                };
            }
            None => ffmpeg::CaptureTarget::Monitor {
                index: settings.monitor_index,
            },
        },
    }
}

pub fn perform_clip(app: &AppHandle, dur_requested: f64) -> Result<String, String> {
    let st = app.state::<Arc<AppState>>();
    let state: Arc<AppState> = st.inner().clone();
    let settings = state.settings.lock().unwrap().clone();
    let app_name = state
        .fg
        .lock()
        .unwrap()
        .as_ref()
        .map(|w| w.app.clone())
        .unwrap_or_default();

    let (dur, lag) = {
        let rec = state.recorder.lock().unwrap();
        rec.clip_window(dur_requested)
            .ok_or_else(|| "no buffered video yet".to_string())?
    };

    let tmp = std::env::temp_dir().join("miclip-clip-audio");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let wavs = state
        .audio
        .lock()
        .unwrap()
        .write_clip_wavs(dur, lag, &tmp);

    let save_dir = PathBuf::from(&settings.save_dir);
    recorder::ensure_save_dir(&save_dir)?;
    let base = settings.clip_name(&app_name, 0);
    let (ffmpeg_path, segments) = {
        let rec = state.recorder.lock().unwrap();
        let segments = rec.closed_segments();
        match state.ffmpeg.lock().unwrap().clone() {
            Some(path) => (path, segments),
            None => return Err("ffmpeg not found".to_string()),
        }
    };
    let out = recorder::encode_clip(
        &ffmpeg_path,
        &segments,
        &settings,
        dur,
        &wavs,
        &save_dir,
        &base,
    )?;
    let _ = std::fs::remove_dir_all(&tmp);

    if settings.sound_enabled {
        let _ = sound::play(
            if settings.sound_path.is_empty() {
                None
            } else {
                Some(&settings.sound_path)
            },
            settings.sound_volume,
            state.resource_dir.as_deref(),
        );
    }
    *state.last_clip.lock().unwrap() = Some(out.to_string_lossy().into_owned());
    let _ = app.emit(
        "clip-saved",
        serde_json::json!({ "path": out.to_string_lossy() }),
    );
    Ok(out.to_string_lossy().into_owned())
}

fn buffer_loop(app: AppHandle) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let st = app.state::<Arc<AppState>>();
        let state: Arc<AppState> = st.inner().clone();
        let settings = state.settings.lock().unwrap().clone();
        let mut rec = state.recorder.lock().unwrap();
        if !settings.buffer_enabled {
            if rec.is_running() {
                rec.stop();
            }
            continue;
        }
        if state.ffmpeg.lock().unwrap().is_none() {
            rec.last_error = Some("ffmpeg not found".into());
            continue;
        }
        let target = desired_target(&settings, &state.fg.lock().unwrap());
        if let Err(e) = rec.ensure_running(&settings, &target) {
            diag::log(&format!("recorder error: {}", e));
            rec.last_error = Some(e);
        } else {
            rec.last_error = None;
        }
    }
}

fn foreground_loop(app: AppHandle) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let st = app.state::<Arc<AppState>>();
        let state: Arc<AppState> = st.inner().clone();
        let Some(fg) = apps::foreground() else {
            continue;
        };
        let mut g = state.fg.lock().unwrap();
        let changed = g
            .as_ref()
            .map(|p| p.title != fg.title || p.app != fg.app)
            .unwrap_or(true);
        *g = Some(fg.clone());
        drop(g);
        if changed {
            let _ = app.emit("foreground", &fg);
        }
    }
}

fn apply_hotkey(state: &AppState, settings: &Settings) -> Result<(), String> {
    let hk = state.hotkey.lock().unwrap();
    match hk.as_ref() {
        Some(handle) => hotkey::set_hotkey(handle, &settings.hotkey),
        None => Err("hotkey thread not running".into()),
    }
}

#[tauri::command]
fn get_settings(state: State<'_, Arc<AppState>>) -> Settings {
    state.settings.lock().unwrap().clone()
}

#[tauri::command]
fn set_settings(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    settings: Settings,
) -> Result<(), String> {
    hotkey::parse_hotkey(&settings.hotkey)?;
    if settings.buffer_secs == 0 || settings.buffer_secs > settings.max_clip_secs {
        return Err("clip length must be between 1s and the max clip length".into());
    }
    if settings.segment_secs == 0 || settings.segment_secs > 10 {
        return Err("segment length must be 1 to 10 seconds".into());
    }
    let old = state.settings.lock().unwrap().clone();
    let audio_changed = settings.audio_fingerprint() != old.audio_fingerprint();
    let hotkey_changed = settings.hotkey != old.hotkey;

    settings::save(&state.config_dir, &settings)?;
    *state.settings.lock().unwrap() = settings.clone();

    if audio_changed {
        state.audio.lock().unwrap().apply(&settings);
    }
    if hotkey_changed {
        apply_hotkey(&state, &settings)?;
    }
    let _ = app.emit("settings-changed", &settings);
    Ok(())
}

#[tauri::command]
#[allow(unused_variables)]
fn list_monitors(state: State<'_, Arc<AppState>>) -> Vec<apps::MonitorInfo> {
    #[cfg(target_os = "macos")]
    if let Some(ffmpeg_path) = state.ffmpeg.lock().unwrap().clone() {
        return ffmpeg::avfoundation_screen_indices(&ffmpeg_path)
            .into_iter()
            .map(|(idx, label)| apps::MonitorInfo {
                index: idx,
                name: format!("Screen {}", label),
                x: 0,
                y: 0,
                width: 0,
                height: 0,
                is_primary: idx == 0,
            })
            .collect();
    }
    apps::monitors()
}

#[tauri::command]
fn list_windows() -> Vec<AppWindow> {
    apps::windows_list()
}

#[derive(Serialize)]
pub struct AudioDevices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub platform: String,
}

#[tauri::command]
fn list_audio_devices() -> AudioDevices {
    use cpal::traits::{DeviceTrait, HostTrait};
    let host = cpal::default_host();
    fn names(iter: Result<impl Iterator<Item = cpal::Device>, cpal::Error>) -> Vec<String> {
        iter.map(|ds| {
            ds.filter_map(|d| d.description().ok())
                .map(|desc| desc.name().to_string())
                .collect()
        })
        .unwrap_or_default()
    }
    AudioDevices {
        inputs: names(host.input_devices()),
        outputs: names(host.output_devices()),
        platform: platform_name(),
    }
}

#[tauri::command]
fn test_sound(state: State<'_, Arc<AppState>>) -> Result<(), String> {
    let settings = state.settings.lock().unwrap().clone();
    sound::play(
        if settings.sound_path.is_empty() {
            None
        } else {
            Some(&settings.sound_path)
        },
        settings.sound_volume,
        state.resource_dir.as_deref(),
    )
}

#[tauri::command]
fn trigger_clip(app: AppHandle) -> Result<String, String> {
    let st = app.state::<Arc<AppState>>();
    let settings = st.settings.lock().unwrap().clone();
    perform_clip(&app, settings.buffer_secs as f64)
}

#[tauri::command]
fn set_buffer_enabled(
    app: AppHandle,
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<(), String> {
    {
        let mut s = state.settings.lock().unwrap();
        s.buffer_enabled = enabled;
    }
    let settings = state.settings.lock().unwrap().clone();
    let _ = settings::save(&state.config_dir, &settings);
    let _ = app.emit("settings-changed", &settings);
    Ok(())
}

#[tauri::command]
fn get_status(state: State<'_, Arc<AppState>>) -> StatusInfo {
    let settings = state.settings.lock().unwrap().clone();
    let rec = state.recorder.lock().unwrap();
    let status = rec.status();
    let current_app = state
        .fg
        .lock()
        .unwrap()
        .as_ref()
        .map(|w| w.app.clone())
        .unwrap_or_default();
    StatusInfo {
        buffering: status.buffering,
        available_secs: status.available_secs,
        error: status.error,
        ffmpeg_found: state.ffmpeg.lock().unwrap().is_some(),
        platform: platform_name(),
        current_app,
        hotkey: settings.hotkey,
        buffer_secs: settings.buffer_secs,
        trigger_mode: format!("{:?}", settings.trigger_mode).to_lowercase(),
        last_clip: state.last_clip.lock().unwrap().clone(),
    }
}

fn platform_name() -> String {
    if cfg!(windows) {
        "windows".into()
    } else if cfg!(target_os = "macos") {
        "macos".into()
    } else {
        "linux".into()
    }
}

fn crash_log_path() -> std::path::PathBuf {
    diag_dir().join("miclip-crash.log")
}

fn diag_dir() -> std::path::PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        return std::path::Path::new(&appdata).join("miclip");
    }
    if let Ok(home) = std::env::var("HOME") {
        return std::path::Path::new(&home).join(".config").join("miclip");
    }
    std::env::temp_dir().join("miclip")
}

fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        let msg = match info.payload().downcast_ref::<&str>() {
            Some(s) => (*s).to_string(),
            None => match info.payload().downcast_ref::<String>() {
                Some(s) => s.clone(),
                None => "unknown panic payload".to_string(),
            },
        };
        let loc = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown location".to_string());
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = format!("[{}] panic in thread '{}' at {}: {}\n", secs, name, loc, msg);
        eprintln!("miclip {}", entry.trim_end());
        let path = crash_log_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            use std::io::Write;
            let _ = f.write_all(entry.as_bytes());
        }
    }));
}

pub fn run() {
    install_panic_hook();
    diag::set_path(diag_dir().join("miclip.log"));
    diag::log("starting miclip");
    match tauri::webview_version() {
        Ok(v) => diag::log(&format!("webview2 {}", v)),
        Err(e) => diag::log(&format!("webview2 version unavailable: {}", e)),
    }
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|app| {
            let config_dir = app
                .path()
                .app_config_dir()
                .unwrap_or_else(|_| std::env::temp_dir().join("miclip"));
            let resource_dir = app.path().resource_dir().ok();
            let settings = settings::load(&config_dir);
            let settings_arc = Arc::new(Mutex::new(settings.clone()));

            let audio = AudioEngine::new();
            let state = Arc::new(AppState {
                settings: settings_arc.clone(),
                recorder: Arc::new(Mutex::new(Recorder::new(PathBuf::new()))),
                audio: Arc::new(Mutex::new(audio)),
                hotkey: Mutex::new(None),
                fg: Arc::new(Mutex::new(None)),
                ffmpeg: Mutex::new(None),
                config_dir,
                resource_dir: resource_dir.clone(),
                last_clip: Mutex::new(None),
            });
            app.manage(state.clone());

            if let Some(ffmpeg_path) = ffmpeg::resolve(&settings, resource_dir.as_deref()) {
                diag::log(&format!("ffmpeg found: {}", ffmpeg_path.display()));
                *state.recorder.lock().unwrap() = Recorder::new(ffmpeg_path.clone());
                *state.ffmpeg.lock().unwrap() = Some(ffmpeg_path);
            } else {
                diag::log("ffmpeg not found");
            }

            state.audio.lock().unwrap().apply(&settings);
            diag::log("audio engine started");

            {
                let app2 = app.handle().clone();
                let settings_for_hotkey = settings_arc.clone();
                match hotkey::spawn_thread(settings_for_hotkey, move |dur| {
                    let _ = perform_clip(&app2, dur);
                }) {
                    Ok(handle) => {
                        *state.hotkey.lock().unwrap() = Some(handle);
                        diag::log("hotkey registered");
                    }
                    Err(e) => {
                        diag::log(&format!("hotkey register failed: {}", e));
                        eprintln!("hotkey register failed: {}", e);
                    }
                }
            }

            {
                let app2 = app.handle().clone();
                std::thread::spawn(move || buffer_loop(app2));
            }
            {
                let app2 = app.handle().clone();
                std::thread::spawn(move || foreground_loop(app2));
            }

            build_tray(app.handle())?;

            let first_run = !settings.first_run_done;
            let disable_gpu = settings.disable_gpu;
            let mut win_builder = tauri::WebviewWindowBuilder::new(
                app,
                "main",
                tauri::WebviewUrl::App("index.html".into()),
            )
            .title("miclip")
            .inner_size(900.0, 640.0)
            .min_inner_size(760.0, 560.0)
            .center()
            .visible(false);
            if disable_gpu {
                win_builder = win_builder.additional_browser_args(
                    "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection --disable-gpu",
                );
            }
            let app_for_load = app.handle().clone();
            win_builder = win_builder.on_page_load(move |_webview, payload| {
                if payload.event() == tauri::webview::PageLoadEvent::Finished {
                    diag::log("page load finished");
                    if first_run {
                        if let Some(w) = app_for_load.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                        diag::log("shown: first run");
                    }
                }
            });
            let window = win_builder.build()?;
            diag::log("window created");

            {
                let w = window.clone();
                window.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        let _ = w.hide();
                        api.prevent_close();
                    }
                });
            }

            diag::log("setup complete");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            set_settings,
            list_monitors,
            list_windows,
            list_audio_devices,
            test_sound,
            trigger_clip,
            set_buffer_enabled,
            get_status
        ])
        .on_window_event(|_window, _event| {})
        .run(tauri::generate_context!())
        .expect("error while running miclip");
}

fn build_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::TrayIconBuilder;

    let show = MenuItem::with_id(app, "show", "Show miclip", true, None::<&str>)?;
    let clip = MenuItem::with_id(app, "clip", "Clip now", true, None::<&str>)?;
    let toggle = MenuItem::with_id(app, "toggle", "Pause buffer", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit miclip", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &clip, &toggle, &quit])?;

    let mut builder = TrayIconBuilder::with_id("miclip-tray").tooltip("miclip");
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder
        .menu(&menu)
        .on_menu_event(|app, event| {
            let state = app.state::<Arc<AppState>>();
            match event.id().as_ref() {
                "show" => {
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
                "clip" => {
                    let settings = state.settings.lock().unwrap().clone();
                    let app2 = app.clone();
                    std::thread::spawn(move || {
                        let _ = perform_clip(&app2, settings.buffer_secs as f64);
                    });
                }
                "toggle" => {
                    let enabled = {
                        let mut s = state.settings.lock().unwrap();
                        s.buffer_enabled = !s.buffer_enabled;
                        s.buffer_enabled
                    };
                    let settings = state.settings.lock().unwrap().clone();
                    let _ = settings::save(&state.config_dir, &settings);
                    let _ = app.emit("settings-changed", &settings);
                    let _ = enabled;
                }
                "quit" => {
                    app.exit(0);
                }
                _ => {}
            }
        })
        .on_tray_icon_event(|tray, event| {
            if let tauri::tray::TrayIconEvent::Click {
                button: tauri::tray::MouseButton::Left,
                button_state: tauri::tray::MouseButtonState::Up,
                ..
            } = event
            {
                if let Some(w) = tray.app_handle().get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
        })
        .build(app)?;
    Ok(())
}
