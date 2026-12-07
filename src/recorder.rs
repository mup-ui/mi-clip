use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use serde::Serialize;

use crate::ffmpeg::{self, CaptureTarget};
use crate::settings::Settings;

#[derive(Debug, Clone, Serialize)]
pub struct RecorderStatus {
    pub buffering: bool,
    pub target: String,
    pub available_secs: f64,
    pub error: Option<String>,
}

pub struct Recorder {
    ffmpeg: PathBuf,
    child: Option<std::process::Child>,
    started_at: Option<Instant>,
    seg_dir: PathBuf,
    fingerprint: String,
    seg_secs: f64,
    last_was_ddagrab: bool,
    /// true when the running recorder already muxes system audio into the
    /// segments (linux pulse monitor), so clips can copy audio from them
    pub audio_in_segments: bool,
    pub last_error: Option<String>,
}

impl Recorder {
    pub fn new(ffmpeg: PathBuf) -> Self {
        Self {
            ffmpeg,
            child: None,
            started_at: None,
            seg_dir: std::env::temp_dir().join("miclip-segments"),
            fingerprint: String::new(),
            seg_secs: 2.0,
            last_was_ddagrab: false,
            audio_in_segments: false,
            last_error: None,
        }
    }

    pub fn status(&self) -> RecorderStatus {
        let buffering = self.child.is_some();
        RecorderStatus {
            buffering,
            target: self.fingerprint.split('|').next().unwrap_or("").to_string(),
            available_secs: self.coverage_secs(),
            error: self.last_error.clone(),
        }
    }

    pub fn coverage_secs(&self) -> f64 {
        match (self.started_at, self.child.is_some()) {
            (Some(started), true) => started.elapsed().as_secs_f64(),
            _ => 0.0,
        }
    }

    pub fn is_running(&self) -> bool {
        self.child.is_some()
    }

    pub fn clip_window(&self, dur_secs: f64) -> Option<(f64, f64)> {
        let closed = self.closed_segments().len() as f64;
        if closed <= 0.0 {
            return None;
        }
        let available = closed * self.seg_secs;
        let started = self.started_at?;
        let lag = (started.elapsed().as_secs_f64() - available).max(0.0);
        let dur = dur_secs.clamp(1.0, available);
        Some((dur, lag))
    }

    pub fn ensure_running(&mut self, settings: &Settings, target: &CaptureTarget) -> Result<(), String> {
        let fp = ffmpeg::video_fingerprint(settings, target);
        if self.child.is_some() {
            let exited = self
                .child
                .as_mut()
                .map(|c| c.try_wait().ok().flatten().is_some())
                .unwrap_or(false);
            if exited {
                if let Some(mut c) = self.child.take() {
                    let code = c.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                    crate::diag::log(&format!("ffmpeg exited early with code {}, restarting", code));
                }
                if self.last_was_ddagrab {
                    crate::ffmpeg::disable_ddagrab();
                    crate::diag::log("ddagrab capture failed, falling back to gdigrab");
                }
                self.started_at = None;
                self.fingerprint.clear();
                // fingerprint changed (ddagrab flag), restart with fresh args
                return self.ensure_running(settings, target);
            } else if fp == self.fingerprint {
                return Ok(());
            } else {
                self.stop();
            }
        }
        self.start(settings, target, &fp)?;
        self.fingerprint = fp;
        Ok(())
    }

    fn start(&mut self, settings: &Settings, target: &CaptureTarget, fp: &str) -> Result<(), String> {
        let _ = fp;
        let _ = std::fs::remove_dir_all(&self.seg_dir);
        std::fs::create_dir_all(&self.seg_dir).map_err(|e| e.to_string())?;

        #[cfg(not(windows))]
        if matches!(target, CaptureTarget::Window { .. }) {
            return Err("window capture is only supported on Windows".into());
        }

        let mut args: Vec<String> = vec![
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-nostdin".into(),
        ];
        args.extend(ffmpeg::video_input_args(settings, target));
        self.last_was_ddagrab = args.iter().any(|a| a.contains("ddagrab"));

        // linux: read the pulse monitor into the same recording so the
        // segments carry system sound and clips get it for free
        #[allow(unused_mut)]
        let mut audio_input: Option<String> = None;
        #[cfg(target_os = "linux")]
        if settings.system_audio {
            match ffmpeg::pulse_monitor_source() {
                Some(src) => {
                    args.push("-f".into());
                    args.push("pulse".into());
                    args.push("-fragment_size".into());
                    args.push("2048".into());
                    args.push("-i".into());
                    args.push(src);
                    audio_input = Some("1:a".into());
                }
                None => {
                    crate::diag::log("no pulse monitor source found, recording without system audio");
                }
            }
        }
        self.audio_in_segments = audio_input.is_some();

        // with two inputs the default stream mapping gets unpredictable, so
        // always map explicitly and run the video filters as a named graph
        args.push("-map".into());
        args.push("0:v".into());
        if let Some(a) = &audio_input {
            args.push("-map".into());
            args.push(a.clone());
        }
        args.extend(ffmpeg::encoder_args(&self.ffmpeg, settings));
        if audio_input.is_some() {
            args.push("-c:a".into());
            args.push("aac".into());
            args.push("-b:a".into());
            args.push(format!("{}k", settings.audio_bitrate_kbps));
        }
        args.push("-threads".into());
        args.push("3".into());
        args.extend(ffmpeg::segment_args(settings, &self.seg_dir));

        let mut cmd = Command::new(&self.ffmpeg);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        }

        let mut child = cmd.spawn().map_err(|e| format!("ffmpeg spawn: {}", e))?;
        crate::diag::log("ffmpeg buffer recorder started");
        let stderr = child.stderr.take();
        if let Some(mut s) = stderr {
            std::thread::spawn(move || {
                use std::io::Read;
                let mut buf = [0u8; 1024];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    eprintln!("ffmpeg: {}", String::from_utf8_lossy(&buf[..n]).trim());
                }
            });
        }
        self.started_at = Some(Instant::now());
        self.seg_secs = settings.segment_secs.max(1) as f64;
        self.child = Some(child);
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.started_at = None;
    }

    pub fn closed_segments(&self) -> Vec<PathBuf> {
        let mut files: Vec<PathBuf> = std::fs::read_dir(&self.seg_dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.path())
                    .filter(|p| {
                        p.extension().map(|e| e == "mp4").unwrap_or(false)
                            && p.file_name()
                                .map(|n| n.to_string_lossy().starts_with("seg_"))
                                .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        files.pop();
        files
    }

    #[allow(dead_code)]
    pub fn segments_ready(&self) -> bool {
        !self.closed_segments().is_empty()
    }
}

#[allow(clippy::too_many_arguments)]
pub fn encode_clip(
    ffmpeg: &Path,
    segments: &[PathBuf],
    settings: &Settings,
    dur_secs: f64,
    audio_wavs: &[PathBuf],
    segments_have_audio: bool,
    save_dir: &Path,
    base_name: &str,
) -> Result<PathBuf, String> {
    if segments.is_empty() {
            return Err("no buffered video yet".into());
        }
        let seg = settings.segment_secs.max(1) as f64;
        let available = segments.len() as f64 * seg;
        let dur = dur_secs.clamp(1.0, available);

        let tmp = std::env::temp_dir().join("miclip-clip");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;

        let list_path = tmp.join("list.txt");
        let mut list = String::new();
        for s in segments {
            list.push_str(&format!("file '{}'\n", s.to_string_lossy().replace('\'', "'\\''")));
        }
        std::fs::write(&list_path, list).map_err(|e| e.to_string())?;

        let name = unique_name(save_dir, base_name);
        let out_path = save_dir.join(format!("{}.mp4", name));

        let mut args: Vec<String> = vec![
            "-y".into(),
            "-hide_banner".into(),
            "-loglevel".into(),
            "error".into(),
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list_path.to_string_lossy().into_owned(),
        ];
        for wav in audio_wavs {
            args.push("-i".into());
            args.push(wav.to_string_lossy().into_owned());
        }
        let offset = available - dur;
        args.push("-ss".into());
        args.push(format!("{:.3}", offset));
        args.push("-t".into());
        args.push(format!("{:.3}", dur));
        args.push("-map".into());
        args.push("0:v:0".into());
        if !audio_wavs.is_empty() {
            if audio_wavs.len() > 1 && settings.separate_audio_tracks {
                args.push("-map".into());
                args.push("1:a:0".into());
                args.push("-map".into());
                args.push("2:a:0".into());
                args.push("-c:a".into());
                args.push("aac".into());
                args.push("-b:a".into());
                args.push(format!("{}k", settings.audio_bitrate_kbps));
            } else if audio_wavs.len() > 1 {
                args.push("-filter_complex".into());
                args.push("[1:a][2:a]amix=inputs=2:duration=first:dropout_transition=0[a]".into());
                args.push("-map".into());
                args.push("[a]".into());
                args.push("-c:a".into());
                args.push("aac".into());
                args.push("-b:a".into());
                args.push(format!("{}k", settings.audio_bitrate_kbps));
            } else {
                args.push("-map".into());
                args.push("1:a:0".into());
                args.push("-c:a".into());
                args.push("aac".into());
                args.push("-b:a".into());
                args.push(format!("{}k", settings.audio_bitrate_kbps));
            }
        } else if segments_have_audio {
            // linux: system audio is already muxed into the segments
            args.push("-map".into());
            args.push("0:a:0".into());
            args.push("-c:a".into());
            args.push("copy".into());
        }
        if settings.precise_trim {
            args.extend(ffmpeg::encoder_args(ffmpeg, settings));
        } else {
            args.push("-c:v".into());
            args.push("copy".into());
        }
        if audio_wavs.is_empty() && !segments_have_audio && settings.precise_trim {
            args.push("-an".into());
        }
        args.push("-movflags".into());
        args.push("+faststart".into());
        args.push(out_path.to_string_lossy().into_owned());

        let mut cmd = Command::new(ffmpeg);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let out = cmd.output().map_err(|e| format!("ffmpeg spawn: {}", e))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("").to_string();
            return Err(format!("clip encode failed: {}", err));
        }
    Ok(out_path)
}

fn unique_name(dir: &Path, base: &str) -> String {
    let mut name = base.to_string();
    let mut n = 0;
    while dir.join(format!("{}.mp4", name)).exists() {
        n += 1;
        name = format!("{}-{}", base, n);
    }
    name
}

pub fn ensure_save_dir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())
}
