use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use crate::settings::Settings;

// ddagrab (Desktop Duplication API) is the preferred capture on windows:
// no GDI screen grabs, so no mouse flicker and much less cpu. if a machine
// cannot do it we flip this off and quietly go back to gdigrab.
static DDAGRAB_OK: AtomicBool = AtomicBool::new(true);

pub fn ddagrab_ok() -> bool {
    cfg!(windows) && DDAGRAB_OK.load(Ordering::SeqCst)
}

pub fn disable_ddagrab() {
    DDAGRAB_OK.store(false, Ordering::SeqCst);
}

#[derive(Debug, Clone, PartialEq)]
pub enum CaptureTarget {
    Monitor { index: usize },
    Window {
        title: String,
        /// present on windows when the window sits fully on a known monitor:
        /// lets us capture the whole monitor with desktop duplication and crop
        /// down to the window, which avoids the gdi mouse flicker
        crop: Option<crate::apps::Crop>,
    },
}

impl CaptureTarget {
    pub fn key(&self) -> String {
        match self {
            CaptureTarget::Monitor { index } => format!("monitor:{}", index),
            CaptureTarget::Window { title, crop } => {
                format!("window:{}|{:?}", title, crop)
            }
        }
    }

    /// which monitor to point ddagrab at, for either target kind
    fn ddagrab_output(&self) -> Option<usize> {
        match self {
            CaptureTarget::Monitor { index } => Some(*index),
            CaptureTarget::Window { crop, .. } => crop.as_ref().map(|c| c.monitor_index),
        }
    }
}

pub fn video_fingerprint(settings: &Settings, target: &CaptureTarget) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}",
        target.key(),
        settings.fps,
        settings.crf,
        settings.preset,
        settings.scale_percent,
        settings.draw_mouse,
        settings.hardware_encode,
        cfg!(target_os = "macos"),
        ddagrab_ok()
    )
}

pub fn resolve(settings: &Settings, exe_dir: Option<&Path>) -> Option<PathBuf> {
    if !settings.ffmpeg_path.is_empty() {
        let p = PathBuf::from(&settings.ffmpeg_path);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Some(dir) = exe_dir {
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        let p = dir.join("ffmpeg").join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    which_ffmpeg()
}

fn which_ffmpeg() -> Option<PathBuf> {
    let name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

pub fn supports_hw_encoder(ffmpeg: &Path, encoder: &str) -> bool {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).contains(encoder),
        Err(_) => false,
    }
}

static HW_CACHE: Mutex<Option<(String, bool)>> = Mutex::new(None);

pub fn hw_encoder_name(ffmpeg: &Path) -> Option<&'static str> {
    let wanted = if cfg!(target_os = "macos") {
        "h264_videotoolbox"
    } else if cfg!(windows) {
        "h264_nvenc"
    } else {
        return None;
    };
    let mut cache = HW_CACHE.lock().ok()?;
    if cache.is_none() {
        let ok = supports_hw_encoder(ffmpeg, wanted);
        *cache = Some((wanted.to_string(), ok));
    }
    let (name, ok) = cache.as_ref()?;
    if *ok {
        Some(Box::leak(name.clone().into_boxed_str()))
    } else {
        None
    }
}

pub fn encoder_args(ffmpeg: &Path, settings: &Settings) -> Vec<String> {
    if settings.hardware_encode {
        if let Some(hw) = hw_encoder_name(ffmpeg) {
            if hw == "h264_videotoolbox" {
                let q = (100u32.saturating_sub(settings.crf * 2)).clamp(1, 100);
                return vec![
                    "-c:v".into(),
                    hw.to_string(),
                    "-q:v".into(),
                    q.to_string(),
                    "-pix_fmt".into(),
                    "yuv420p".into(),
                ];
            }
            return vec![
                "-c:v".into(),
                hw.to_string(),
                "-preset".into(),
                "p1".into(),
                "-cq".into(),
                settings.crf.to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ];
        }
    }
    vec![
        "-c:v".into(),
        "libx264".into(),
        "-preset".into(),
        settings.preset.clone(),
        "-crf".into(),
        settings.crf.to_string(),
        // keep the encoder lean, a big lookahead eats ram for no gain here
        "-x264-params".into(),
        "rc-lookahead=10".into(),
        "-pix_fmt".into(),
        "yuv420p".into(),
    ]
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn avfoundation_screen_indices(ffmpeg: &Path) -> Vec<(usize, String)> {
    let out = Command::new(ffmpeg)
        .args(["-hide_banner", "-f", "avfoundation", "-list_devices", "true", "-i", ""])
        .output();
    let mut screens = Vec::new();
    if let Ok(o) = out {
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&o.stderr),
            String::from_utf8_lossy(&o.stdout)
        );
        for line in text.lines() {
            if !line.contains("Capture screen") {
                continue;
            }
            if let Some(start) = line.find('[') {
                if let Some(end) = line[start + 1..].find(']') {
                    if let Ok(idx) = line[start + 1..start + 1 + end].trim().parse::<usize>() {
                        let label = line
                            .rsplit("Capture screen")
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        screens.push((idx, label));
                    }
                }
            }
        }
    }
    screens
}

pub fn video_input_args(settings: &Settings, target: &CaptureTarget) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    let mut filters: Vec<String> = Vec::new();
    let fps = settings.fps.to_string();
    if cfg!(windows) {
        if target.ddagrab_output().is_some() && ddagrab_ok() {
            // desktop duplication: captures straight on the gpu, no flicker.
            // window capture rides the same path and crops to the window.
            let idx = target.ddagrab_output().unwrap_or(0);
            args.push("-f".into());
            args.push("lavfi".into());
            args.push("-i".into());
            args.push(format!(
                "ddagrab=output_idx={}:framerate={}:draw_mouse={}",
                idx,
                settings.fps,
                if settings.draw_mouse { 1 } else { 0 }
            ));
            filters.push("hwdownload".into());
            filters.push("format=bgra".into());
            if let CaptureTarget::Window {
                crop: Some(c), ..
            } = target
            {
                if c.is_usable() {
                    filters.push(format!(
                        "crop={}:{}:{}:{}",
                        c.width, c.height, c.x, c.y
                    ));
                }
            }
        } else {
            args.push("-f".into());
            args.push("gdigrab".into());
            args.push("-framerate".into());
            args.push(settings.fps.to_string());
            args.push("-draw_mouse".into());
            args.push(if settings.draw_mouse { "1" } else { "0" }.into());
            match target {
                CaptureTarget::Monitor { index } => {
                    if let Some(m) = crate::apps::monitors().get(*index) {
                        if m.x != 0 || m.y != 0 {
                            args.push("-offset_x".into());
                            args.push(m.x.to_string());
                            args.push("-offset_y".into());
                            args.push(m.y.to_string());
                        }
                        args.push("-video_size".into());
                        args.push(format!("{}x{}", m.width, m.height));
                    }
                    args.push("-i".into());
                    args.push("desktop".into());
                }
                CaptureTarget::Window { title, .. } => {
                    args.push("-i".into());
                    args.push(format!("title={}", title));
                }
            }
        }
    } else if cfg!(target_os = "macos") {
        args.push("-f".into());
        args.push("avfoundation".into());
        args.push("-framerate".into());
        args.push(fps);
        args.push("-pixel_format".into());
        args.push("uyvy422".into());
        args.push("-i".into());
        let idx = match target {
            CaptureTarget::Monitor { index } => *index,
            CaptureTarget::Window { .. } => 0,
        };
        args.push(format!("{}:none", idx));
    } else {
        args.push("-f".into());
        args.push("x11grab".into());
        args.push("-framerate".into());
        args.push(fps);
        args.push("-draw_mouse".into());
        args.push(if settings.draw_mouse { "1" } else { "0" }.into());
        let display = std::env::var("DISPLAY").unwrap_or_else(|_| ":0".into());
        let mut input = display.clone();
        if let CaptureTarget::Monitor { index } = target {
            // grab just this monitor instead of the whole root window
            if let Some(m) = crate::apps::monitors().into_iter().nth(*index) {
                if m.width > 0 {
                    args.push("-video_size".into());
                    args.push(format!("{}x{}", m.width, m.height));
                    input = format!("{}+{},{}", display, m.x, m.y);
                }
            }
        }
        args.push("-i".into());
        args.push(input);
    }

    if settings.scale_percent > 0 && settings.scale_percent != 100 {
        let p = settings.scale_percent as f64 / 100.0;
        filters.push(format!(
            "scale=trunc(iw*{}/2)*2:trunc(ih*{}/2)*2",
            p, p
        ));
    }
    if !filters.is_empty() {
        args.push("-vf".into());
        args.push(filters.join(","));
    }
    args
}

pub fn segment_args(settings: &Settings, seg_dir: &Path) -> Vec<String> {
    let seg = settings.segment_secs.max(1);
    vec![
        "-force_key_frames".into(),
        format!("expr:gte(t,n_forced*{})", seg),
        "-f".into(),
        "segment".into(),
        "-segment_time".into(),
        seg.to_string(),
        "-segment_format".into(),
        "mp4".into(),
        "-reset_timestamps".into(),
        "1".into(),
        seg_dir
            .join("seg_%05d.mp4")
            .to_string_lossy()
            .into_owned(),
    ]
}

/// on linux the system sound loopback is the pulse/pipewire monitor source of
/// the default sink. ffmpeg can read it directly, so the buffer recorder muxes
/// it straight into the segments and clips carry system audio with no extra
/// plumbing.
#[cfg(target_os = "linux")]
pub fn pulse_monitor_source() -> Option<String> {
    let out = Command::new("pactl")
        .args(["get-default-sink"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let sink = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let monitor = format!("{}.monitor", sink);
    let sources = Command::new("pactl")
        .args(["list", "short", "sources"])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&sources.stdout);
    let mut any_monitor = None;
    for line in text.lines() {
        let Some(name) = line.split('\t').nth(1) else {
            continue;
        };
        if name == monitor {
            return Some(monitor);
        }
        if name.ends_with(".monitor") && any_monitor.is_none() {
            any_monitor = Some(name.to_string());
        }
    }
    any_monitor
}
