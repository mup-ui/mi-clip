use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TriggerMode {
    Tap,
    Hold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    Monitor,
    FocusedApp,
    SpecificWindow,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchedApp {
    pub name: String,
    pub focus_capture: bool,
}

impl WatchedApp {
    pub fn new(name: &str, focus_capture: bool) -> Self {
        Self {
            name: name.to_string(),
            focus_capture,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub buffer_secs: u32,
    pub max_clip_secs: u32,
    pub hotkey: String,
    pub trigger_mode: TriggerMode,
    pub save_dir: String,
    pub filename_pattern: String,
    pub sound_enabled: bool,
    pub sound_volume: f32,
    pub sound_path: String,
    pub capture_mode: CaptureMode,
    pub monitor_index: usize,
    pub specific_window_title: String,
    pub fps: u32,
    pub crf: u32,
    pub preset: String,
    pub scale_percent: u32,
    pub draw_mouse: bool,
    pub hardware_encode: bool,
    pub system_audio: bool,
    pub mic_audio: bool,
    pub mic_device: String,
    pub system_device: String,
    pub audio_bitrate_kbps: u32,
    pub separate_audio_tracks: bool,
    pub app_audio_process: String,
    #[serde(default)]
    pub app_audio_processes: Vec<String>,
    pub watched_apps: Vec<WatchedApp>,
    pub notify_on_app_switch: bool,
    pub precise_trim: bool,
    pub segment_secs: u32,
    pub ffmpeg_path: String,
    pub buffer_enabled: bool,
    pub theme: String,
    pub reduce_motion: bool,
    pub first_run_done: bool,
    pub autostart: bool,
    #[serde(default = "default_true")]
    pub check_updates: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            buffer_secs: 30,
            max_clip_secs: 300,
            hotkey: "F2".to_string(),
            trigger_mode: TriggerMode::Tap,
            save_dir: default_save_dir().to_string_lossy().into_owned(),
            filename_pattern: "miclip-{date}_{time}".to_string(),
            sound_enabled: true,
            sound_volume: 0.8,
            sound_path: String::new(),
            capture_mode: CaptureMode::Monitor,
            monitor_index: 0,
            specific_window_title: String::new(),
            fps: 30,
            crf: 23,
            preset: "veryfast".to_string(),
            scale_percent: 100,
            draw_mouse: true,
            hardware_encode: true,
            system_audio: true,
            mic_audio: false,
            mic_device: String::new(),
            system_device: String::new(),
            audio_bitrate_kbps: 192,
            separate_audio_tracks: false,
            app_audio_process: String::new(),
            app_audio_processes: Vec::new(),
            watched_apps: Vec::new(),
            notify_on_app_switch: true,
            precise_trim: true,
            // short segments mean the newest second of footage is always
            // almost in the buffer when the hotkey lands
            segment_secs: 1,
            ffmpeg_path: String::new(),
            buffer_enabled: true,
            theme: "dark".to_string(),
            reduce_motion: false,
            first_run_done: false,
            autostart: false,
            check_updates: true,
        }
    }
}

impl Settings {
    pub fn audio_fingerprint(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}|{}|{}",
            self.system_audio,
            self.mic_audio,
            self.mic_device,
            self.system_device,
            self.app_audio_processes.join(","),
            self.max_clip_secs,
            self.separate_audio_tracks,
            cfg!(windows)
        )
    }

    pub fn clip_name(&self, app_name: &str, unique: usize) -> String {
        let now = chrono_now();
        let name = self
            .filename_pattern
            .replace("{date}", &now.0)
            .replace("{time}", &now.1)
            .replace("{app}", &sanitize(app_name));
        let mut name = sanitize(&name);
        if name.is_empty() {
            name = "miclip".to_string();
        }
        if unique > 0 {
            name = format!("{}-{}", name, unique);
        }
        name
    }
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn chrono_now() -> (String, String) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = now / 86_400;
    let secs = now % 86_400;
    let (y, m, d) = civil_from_days(days as i64);
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{:02}{:02}{:02}", secs / 3600, (secs % 3600) / 60, secs % 60),
    )
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn default_true() -> bool {
    true
}

pub fn default_save_dir() -> PathBuf {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    let mut p = PathBuf::from(home);
    p.push("Videos");
    p.push("miclip");
    p
}

pub fn config_path(app_dir: &PathBuf) -> PathBuf {
    app_dir.join("settings.json")
}

pub fn load(app_dir: &PathBuf) -> Settings {
    let path = config_path(app_dir);
    let mut s = match fs::read_to_string(&path) {
        Ok(txt) => serde_json::from_str::<Settings>(&txt).unwrap_or_default(),
        Err(_) => Settings::default(),
    };
    // older versions stored a single app name, carry it over
    if !s.app_audio_process.is_empty() && s.app_audio_processes.is_empty() {
        s.app_audio_processes.push(s.app_audio_process.clone());
    }
    s
}

pub fn save(app_dir: &PathBuf, settings: &Settings) -> Result<(), String> {
    let path = config_path(app_dir);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let txt = serde_json::to_string_pretty(settings).map_err(|e| e.to_string())?;
    fs::write(&path, txt).map_err(|e| e.to_string())
}
