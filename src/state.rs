use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};

use crate::apps::AppWindow;
use crate::audio::AudioEngine;
use crate::recorder::Recorder;
use crate::settings::{CaptureMode, Settings};

pub struct AppState {
    pub settings: Arc<Mutex<Settings>>,
    pub recorder: Arc<Mutex<Recorder>>,
    pub audio: Arc<Mutex<AudioEngine>>,
    pub hotkey: Mutex<Option<crate::hotkey::HotkeyHandle>>,
    pub fg: Arc<Mutex<Option<AppWindow>>>,
    pub ffmpeg: Mutex<Option<PathBuf>>,
    pub config_dir: PathBuf,
    pub events: Sender<AppEvent>,
    pub quitting: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Debug, Clone)]
pub enum AppEvent {
    ClipSaved(String),
    ClipFailed(String),
    Foreground(AppWindow),
    UpdateAvailable(String, String),
    UpdateUpToDate,
    UpdateFailed(String),
    PickedSaveDir(String),
    PickedSoundFile(String),
    PickedAppExes(Vec<String>),
    UpdateReady(String),
}

#[derive(Debug, Clone, serde::Serialize)]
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
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioDevices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub platform: String,
}

pub fn platform_name() -> String {
    if cfg!(windows) {
        "windows".into()
    } else if cfg!(target_os = "macos") {
        "macos".into()
    } else {
        "linux".into()
    }
}

pub fn audio_devices() -> AudioDevices {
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
    let mut inputs = names(host.input_devices());
    let mut outputs = names(host.output_devices());
    // right after boot or when an audio driver just changed the first
    // enumeration can come back empty, so give it one more shot
    if inputs.is_empty() || outputs.is_empty() {
        std::thread::sleep(std::time::Duration::from_millis(500));
        if inputs.is_empty() {
            inputs = names(host.input_devices());
        }
        if outputs.is_empty() {
            outputs = names(host.output_devices());
        }
    }
    // cpal can come up empty on some windows setups, fall back to a direct
    // wasapi enumeration before giving up
    #[cfg(windows)]
    if inputs.is_empty() || outputs.is_empty() {
        let (wi, wo) = wasapi_device_names();
        if inputs.is_empty() && !wi.is_empty() {
            crate::diag::log("cpal found no inputs, using wasapi list");
            inputs = wi;
        }
        if outputs.is_empty() && !wo.is_empty() {
            crate::diag::log("cpal found no outputs, using wasapi list");
            outputs = wo;
        }
    }
    crate::diag::log(&format!(
        "audio devices: {} inputs, {} outputs",
        inputs.len(),
        outputs.len()
    ));
    AudioDevices {
        inputs,
        outputs,
        platform: platform_name(),
    }
}

#[cfg(windows)]
fn wasapi_device_names() -> (Vec<String>, Vec<String>) {
    use wasapi::{DeviceEnumerator, Direction};
    let grab = |dir: Direction| -> Vec<String> {
        (|| -> Result<Vec<String>, String> {
            wasapi::initialize_mta()
                .is_ok()
                .then_some(())
                .ok_or_else(|| "com init failed".to_string())?;
            let collection = DeviceEnumerator::new()
                .map_err(|e| e.to_string())?
                .get_device_collection(dir)
                .map_err(|e| e.to_string())?;
            let count = collection.get_nbr_devices().map_err(|e| e.to_string())?;
            let mut names = Vec::new();
            for i in 0..count {
                if let Ok(d) = collection.get_device_at_index(i) {
                    if let Ok(n) = d.get_friendlyname() {
                        names.push(n);
                    }
                }
            }
            Ok(names)
        })()
        .unwrap_or_default()
    };
    let inputs = grab(Direction::Capture);
    let outputs = grab(Direction::Render);
    (inputs, outputs)
}

fn desired_target(settings: &Settings, fg: &Option<AppWindow>) -> crate::ffmpeg::CaptureTarget {
    if let Some(fg) = fg {
        if let Some(rule) = crate::apps::find_watch_rule(settings, &fg.app) {
            if rule.focus_capture {
                #[cfg(windows)]
                return crate::ffmpeg::CaptureTarget::Window {
                    title: fg.title.clone(),
                    crop: fg.crop.clone(),
                };
                #[cfg(not(windows))]
                return crate::ffmpeg::CaptureTarget::Monitor {
                    index: fg.monitor_index,
                };
            }
        }
    }
    match settings.capture_mode {
        CaptureMode::Monitor => crate::ffmpeg::CaptureTarget::Monitor {
            index: settings.monitor_index,
        },
        CaptureMode::SpecificWindow => {
            // we only get a crop when that exact window is focused (the cheap
            // single window probe), otherwise fall back to the gdi path
            let crop = fg
                .as_ref()
                .filter(|w| w.title == settings.specific_window_title)
                .and_then(|w| w.crop.clone());
            crate::ffmpeg::CaptureTarget::Window {
                title: settings.specific_window_title.clone(),
                crop,
            }
        }
        CaptureMode::FocusedApp => match fg {
            Some(fg) => {
                #[cfg(windows)]
                return crate::ffmpeg::CaptureTarget::Window {
                    title: fg.title.clone(),
                    crop: fg.crop.clone(),
                };
                #[cfg(not(windows))]
                return crate::ffmpeg::CaptureTarget::Monitor {
                    index: fg.monitor_index,
                };
            }
            None => crate::ffmpeg::CaptureTarget::Monitor {
                index: settings.monitor_index,
            },
        },
    }
}

/// windows controlled folder access (ransomware protection) silently blocks
/// unknown apps from writing to folders like Videos. translate that into
/// something a human can act on.
fn friendly_save_err(e: String) -> String {
    let l = e.to_lowercase();
    if l.contains("permission denied")
        || l.contains("access is denied")
        || l.contains("operation not permitted")
        || l.contains("os error 5")
    {
        format!(
            "Windows blocked saving this clip (controlled folder access). Open Windows Security > Virus & threat protection > Ransomware protection and allow miclip or ffmpeg. Original error: {}",
            e
        )
    } else {
        e
    }
}

/// one clip at a time. a double tap or a tray click while an encode is still
/// running would just queue two encodes of the same footage, so skip instead.
static CLIP_BUSY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn perform_clip(state: &Arc<AppState>, dur_requested: f64) -> Result<String, String> {
    use std::sync::atomic::Ordering;
    if CLIP_BUSY
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("still saving the previous clip".into());
    }
    let result = perform_clip_inner(state, dur_requested);
    CLIP_BUSY.store(false, Ordering::SeqCst);
    trim_memory();
    result
}

fn perform_clip_inner(state: &Arc<AppState>, dur_requested: f64) -> Result<String, String> {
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

    // play the sound the moment the key lands, not after the encode finishes.
    // waiting for the save makes the clip feel slow even when it is not.
    if settings.sound_enabled {
        let _ = crate::sound::play(
            if settings.sound_path.is_empty() {
                None
            } else {
                Some(&settings.sound_path)
            },
            settings.sound_volume,
        );
    }

    let tmp = std::env::temp_dir().join("miclip-clip-audio");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| friendly_save_err(e.to_string()))?;
    let wavs = state
        .audio
        .lock()
        .unwrap()
        .write_clip_wavs(dur, lag, &tmp);

    let save_dir = PathBuf::from(&settings.save_dir);
    crate::recorder::ensure_save_dir(&save_dir).map_err(friendly_save_err)?;
    let base = settings.clip_name(&app_name, 0);
    let (ffmpeg_path, segments) = {
        let rec = state.recorder.lock().unwrap();
        let segments = rec.closed_segments();
        match state.ffmpeg.lock().unwrap().clone() {
            Some(path) => (path, segments),
            None => return Err("ffmpeg not found".to_string()),
        }
    };
    let segments_have_audio = {
        let rec = state.recorder.lock().unwrap();
        rec.audio_in_segments
    };
    let out = crate::recorder::encode_clip(
        &ffmpeg_path,
        &segments,
        &settings,
        dur,
        &wavs,
        segments_have_audio,
        &save_dir,
        &base,
    )
    .map_err(friendly_save_err)?;
    let _ = std::fs::remove_dir_all(&tmp);

    let _ = state
        .events
        .send(AppEvent::ClipSaved(out.to_string_lossy().into_owned()));
    Ok(out.to_string_lossy().into_owned())
}

pub fn buffer_loop(state: Arc<AppState>) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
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
            crate::diag::log(&format!("recorder error: {}", e));
            rec.last_error = Some(e);
        } else {
            rec.last_error = None;
        }
    }
}

pub fn foreground_loop(state: Arc<AppState>) {
    loop {
        std::thread::sleep(std::time::Duration::from_secs(1));
        let Some(fg) = crate::apps::foreground() else {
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
            let _ = state.events.send(AppEvent::Foreground(fg));
        }
    }
}

pub fn apply_hotkey(state: &AppState, settings: &Settings) -> Result<(), String> {
    let hk = state.hotkey.lock().unwrap();
    match hk.as_ref() {
        Some(handle) => crate::hotkey::set_hotkey(handle, &settings.hotkey),
        None => Err("hotkey thread not running".into()),
    }
}

pub fn validate_settings(settings: &Settings) -> Result<(), String> {
    crate::hotkey::parse_hotkey(&settings.hotkey)?;
    if settings.buffer_secs == 0 || settings.buffer_secs > settings.max_clip_secs {
        return Err("clip length must be between 1s and the max clip length".into());
    }
    if settings.segment_secs == 0 || settings.segment_secs > 10 {
        return Err("segment length must be 1 to 10 seconds".into());
    }
    Ok(())
}

pub fn apply_settings(state: &AppState, settings: Settings) -> Result<(), String> {
    validate_settings(&settings)?;
    let old = state.settings.lock().unwrap().clone();
    let audio_changed = settings.audio_fingerprint() != old.audio_fingerprint();
    let hotkey_changed = settings.hotkey != old.hotkey;

    crate::settings::save(&state.config_dir, &settings)?;
    *state.settings.lock().unwrap() = settings.clone();

    if audio_changed {
        state.audio.lock().unwrap().apply(&settings);
    }
    if hotkey_changed {
        apply_hotkey(state, &settings)?;
    }
    Ok(())
}

pub fn status(state: &AppState) -> StatusInfo {
    let settings = state.settings.lock().unwrap().clone();
    let rec = state.recorder.lock().unwrap();
    let st = rec.status();
    let current_app = state
        .fg
        .lock()
        .unwrap()
        .as_ref()
        .map(|w| w.app.clone())
        .unwrap_or_default();
    StatusInfo {
        buffering: st.buffering,
        available_secs: st.available_secs,
        error: st.error,
        ffmpeg_found: state.ffmpeg.lock().unwrap().is_some(),
        platform: platform_name(),
        current_app,
        hotkey: settings.hotkey,
        buffer_secs: settings.buffer_secs,
        trigger_mode: format!("{:?}", settings.trigger_mode).to_lowercase(),
    }
}

/// hands idle pages back so the task manager number stays small. soft faults
/// only, anything we actually use comes right back.
pub fn trim_memory() {
    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::Threading::{
            GetCurrentProcess, SetProcessWorkingSetSize,
        };
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

pub fn diag_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        return std::path::Path::new(&appdata).join("miclip");
    }
    if let Ok(home) = std::env::var("HOME") {
        return std::path::Path::new(&home).join(".config").join("miclip");
    }
    std::env::temp_dir().join("miclip")
}

pub fn crash_log_path() -> PathBuf {
    diag_dir().join("miclip-crash.log")
}

pub fn install_panic_hook() {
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
