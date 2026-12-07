#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_icon;
mod apps;
mod audio;
mod autostart;
mod diag;
mod ffmpeg;
mod hotkey;
mod recorder;
mod settings;
mod sound;
mod state;
mod tray;
mod ui;
mod update;
#[cfg(windows)]
mod windows_audio;

use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

fn main() {
    state::install_panic_hook();
    diag::set_path(state::diag_dir().join("miclip.log"));
    diag::log("starting miclip");

    // Single instance guard: a second launch just exits.
    let listener = match std::net::TcpListener::bind("127.0.0.1:45459") {
        Ok(l) => Some(l),
        Err(_) => {
            diag::log("already running, exiting");
            return;
        }
    };

    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let config_dir = state::diag_dir();
    let settings = settings::load(&config_dir);
    let first_run = !settings.first_run_done;

    let ffmpeg_path = ffmpeg::resolve(&settings, exe_dir.as_deref());
    match &ffmpeg_path {
        Some(p) => diag::log(&format!("ffmpeg found: {}", p.display())),
        None => diag::log("ffmpeg not found"),
    }

    let (etx, erx) = mpsc::channel();
    let state = Arc::new(state::AppState {
        settings: Arc::new(Mutex::new(settings.clone())),
        recorder: Arc::new(Mutex::new(recorder::Recorder::new(
            ffmpeg_path.clone().unwrap_or_default(),
        ))),
        audio: Arc::new(Mutex::new(audio::AudioEngine::new())),
        hotkey: Mutex::new(None),
        fg: Arc::new(Mutex::new(None)),
        ffmpeg: Mutex::new(ffmpeg_path),
        config_dir,
        events: etx,
        quitting: Arc::new(AtomicBool::new(false)),
    });

    state.audio.lock().unwrap().apply(&settings);
    diag::log("audio engine started");

    {
        let st = state.clone();
        match hotkey::spawn_thread(state.settings.clone(), move |dur| {
            if let Err(e) = state::perform_clip(&st, dur) {
                // a second tap while the previous clip is still saving is not
                // an error worth a toast
                if e != "still saving the previous clip" {
                    let _ = st.events.send(state::AppEvent::ClipFailed(e));
                }
            }
        }) {
            Ok(handle) => {
                *state.hotkey.lock().unwrap() = Some(handle);
                diag::log("hotkey registered");
            }
            Err(e) => {
                diag::log(&format!("hotkey register failed: {}", e));
            }
        }
    }

    {
        let st = state.clone();
        std::thread::spawn(move || state::buffer_loop(st));
    }
    {
        let st = state.clone();
        std::thread::spawn(move || state::foreground_loop(st));
    }

    let tray = app_icon::load_tray_icon().and_then(|icon| match tray::create(icon) {
        Ok(t) => Some(t),
        Err(e) => {
            diag::log(&format!("tray failed: {}", e));
            None
        }
    });
    diag::log("setup complete");
    state::trim_memory();
    {
        std::thread::spawn(|| loop {
            std::thread::sleep(std::time::Duration::from_secs(120));
            state::trim_memory();
        });
    }

    let mut viewport = eframe::egui::ViewportBuilder::default()
        .with_inner_size([900.0, 640.0])
        .with_min_inner_size([760.0, 560.0])
        .with_title("miclip");
    if let Some(ic) = app_icon::load() {
        viewport = viewport.with_icon(eframe::egui::IconData {
            width: ic.width,
            height: ic.height,
            rgba: ic.rgba,
        });
    }
    if !first_run {
        viewport = viewport.with_visible(false);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    let app_state = state.clone();
    let result = eframe::run_native(
        "miclip",
        options,
        Box::new(move |cc| {
            Ok(Box::new(ui::MiclipApp::new(
                cc,
                app_state,
                erx,
                tray,
                first_run,
            )) as Box<dyn eframe::App>)
        }),
    );
    drop(listener);

    match result {
        Ok(()) => diag::log("exited"),
        Err(e) => {
            diag::log(&format!("window error: {}", e));
            eprintln!("miclip window error: {}", e);
            std::process::exit(1);
        }
    }
}
