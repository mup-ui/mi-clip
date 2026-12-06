use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use crate::settings::Settings;

pub struct Ring {
    // stored as i16 (what the wav export uses anyway) and grown lazily, so a
    // 5 minute ring costs 60mb only after 5 minutes of actual audio instead of
    // 121mb of zeros the moment the app opens
    data: Vec<i16>,
    cap_samples: usize,
    pub rate: u32,
    pub channels: u16,
    pos: usize,
    filled: usize,
}

impl Ring {
    pub fn new(cap_secs: u32, rate: u32, channels: u16) -> Self {
        let cap_samples = (cap_secs.max(1) as usize)
            * rate as usize
            * channels as usize;
        Self {
            data: Vec::new(),
            cap_samples,
            rate,
            channels,
            pos: 0,
            filled: 0,
        }
    }

    pub fn push(&mut self, samples: &[f32]) {
        for &s in samples {
            let v = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
            if self.data.len() < self.cap_samples {
                self.data.push(v);
                self.pos = self.data.len() % self.cap_samples;
            } else {
                self.data[self.pos] = v;
                self.pos = (self.pos + 1) % self.cap_samples;
            }
        }
        self.filled = (self.filled + samples.len()).min(self.cap_samples);
    }

    pub fn frames_available(&self) -> usize {
        self.filled / self.channels as usize
    }

    pub fn last(&self, frames: usize) -> Vec<f32> {
        let take = frames.min(self.frames_available());
        let n = take * self.channels as usize;
        let mut out = Vec::with_capacity(n);
        if n == 0 {
            return out;
        }
        let start = (self.pos + self.data.len() - n) % self.data.len();
        if start + n <= self.data.len() {
            out.extend(self.data[start..start + n].iter().map(|&v| v as f32 / 32768.0));
        } else {
            out.extend(self.data[start..].iter().map(|&v| v as f32 / 32768.0));
            out.extend(
                self.data[..n - (self.data.len() - start)]
                    .iter()
                    .map(|&v| v as f32 / 32768.0),
            );
        }
        out
    }
}

pub type Rings = Arc<Mutex<BTreeMap<String, Arc<Mutex<Ring>>>>>;

fn get_ring(rings: &Rings, label: &str, rate: u32, channels: u16, cap_secs: u32) -> Arc<Mutex<Ring>> {
    let mut map = rings.lock().unwrap();
    let entry = map
        .entry(label.to_string())
        .or_insert_with(|| Arc::new(Mutex::new(Ring::new(cap_secs, rate, channels))));
    let mut ring = entry.lock().unwrap();
    if ring.rate != rate || ring.channels != channels {
        *ring = Ring::new(cap_secs, rate, channels);
    }
    entry.clone()
}

pub fn get_ring_shared(
    rings: &Rings,
    label: &str,
    rate: u32,
    channels: u16,
    cap_secs: u32,
) -> Arc<Mutex<Ring>> {
    get_ring(rings, label, rate, channels, cap_secs)
}

pub struct AudioEngine {
    pub rings: Rings,
    stop: Arc<AtomicBool>,
    threads: Mutex<Vec<JoinHandle<()>>>,
    streams: Mutex<Vec<cpal::Stream>>,
    fingerprint: String,
}

impl AudioEngine {
    pub fn new() -> Self {
        Self {
            rings: Arc::new(Mutex::new(BTreeMap::new())),
            stop: Arc::new(AtomicBool::new(false)),
            threads: Mutex::new(Vec::new()),
            streams: Mutex::new(Vec::new()),
            fingerprint: String::new(),
        }
    }

    pub fn apply(&mut self, settings: &Settings) {
        let fp = settings.audio_fingerprint();
        if fp == self.fingerprint {
            return;
        }
        self.stop_all();
        self.rings.lock().unwrap().clear();
        self.fingerprint = fp;
        self.start(settings);
    }

    fn start(&mut self, settings: &Settings) {
        let cap_secs = settings.max_clip_secs + 16;
        if settings.mic_audio {
            self.spawn_mic(settings.mic_device.clone(), "mic", cap_secs);
        }
        if settings.system_audio {
            #[cfg(windows)]
            {
                let device = if settings.system_device.is_empty() {
                    None
                } else {
                    Some(settings.system_device.clone())
                };
                self.spawn_windows_loopback(device, "system", cap_secs, None);
            }
            #[cfg(not(windows))]
            {
                if !settings.system_device.is_empty() {
                    self.spawn_mic(settings.system_device.clone(), "system", cap_secs);
                }
            }
        }
        #[cfg(windows)]
        for app in &settings.app_audio_processes {
            let app = app.trim();
            if app.is_empty() {
                continue;
            }
            self.spawn_windows_loopback(None, "app", cap_secs, Some(app.to_string()));
        }
    }

    fn spawn_mic(&mut self, device_name: String, label: &'static str, cap_secs: u32) {
        let stop = self.stop.clone();
        let rings = self.rings.clone();
        let handle = std::thread::spawn(move || {
            mic_capture_loop(stop, rings, device_name, label, cap_secs);
        });
        self.threads.lock().unwrap().push(handle);
    }

    #[cfg(windows)]
    fn spawn_windows_loopback(
        &mut self,
        device_name: Option<String>,
        label: &'static str,
        cap_secs: u32,
        app_process: Option<String>,
    ) {
        let stop = self.stop.clone();
        let rings = self.rings.clone();
        let handle = std::thread::spawn(move || {
            crate::windows_audio::loopback_loop(stop, rings, device_name, label, cap_secs, app_process);
        });
        self.threads.lock().unwrap().push(handle);
    }

    fn stop_all(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let mut streams = self.streams.lock().unwrap();
        streams.clear();
        let threads: Vec<JoinHandle<()>> = std::mem::take(&mut *self.threads.lock().unwrap());
        for t in threads {
            let _ = t.join();
        }
        self.stop = Arc::new(AtomicBool::new(false));
    }

    #[allow(dead_code)]
    pub fn labels(&self) -> Vec<String> {
        self.rings.lock().unwrap().keys().cloned().collect()
    }

    pub fn write_clip_wavs(&self, dur_secs: f64, lag_secs: f64, dir: &std::path::Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let rings = self.rings.lock().unwrap();
        let has_app = rings.contains_key("app");
        for (label, ring) in rings.iter() {
            if *label == "system" && has_app {
                continue;
            }
            let ring = ring.lock().unwrap();
            if ring.frames_available() == 0 {
                continue;
            }
            let total_frames = (dur_secs + lag_secs) * ring.rate as f64;
            let take_frames = (total_frames as usize).min(ring.frames_available());
            let ch = ring.channels as usize;
            let lag_samples =
                ((lag_secs * ring.rate as f64) as usize * ch).min(take_frames * ch);
            if take_frames * ch <= lag_samples {
                continue;
            }
            let mut samples = ring.last(take_frames);
            let keep = samples.len() - lag_samples;
            samples.truncate(keep);
            let name = if *label == "mic" { "mic" } else { "audio" };
            let path = dir.join(format!("{}.wav", name));
            if write_wav(&path, ring.rate, ring.channels, &samples).is_ok() {
                out.push(path);
            }
        }
        out
    }
}

pub fn write_wav(
    path: &std::path::Path,
    rate: u32,
    channels: u16,
    samples: &[f32],
) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels,
        sample_rate: rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for &s in samples {
        writer.write_sample(s).map_err(|e| e.to_string())?;
    }
    writer.finalize().map_err(|e| e.to_string())
}

fn mic_capture_loop(
    stop: Arc<AtomicBool>,
    rings: Rings,
    device_name: String,
    label: &'static str,
    cap_secs: u32,
) {
    while !stop.load(Ordering::SeqCst) {
        match run_mic(&stop, &rings, &device_name, label, cap_secs) {
            Ok(()) => break,
            Err(e) => {
                eprintln!("mic capture error: {}", e);
                crate::diag::log(&format!("mic capture error: {}", e));
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }
    }
}

fn run_mic(
    stop: &Arc<AtomicBool>,
    rings: &Rings,
    device_name: &str,
    label: &'static str,
    cap_secs: u32,
) -> Result<(), String> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

    let host = cpal::default_host();
    let device = if device_name.is_empty() {
        host.default_input_device()
    } else {
        host.input_devices()
            .map_err(|e| e.to_string())?
            .find(|d| {
                d.description()
                    .map(|desc| desc.name() == device_name)
                    .unwrap_or(false)
            })
    }
    .ok_or_else(|| format!("mic '{}' not found", if device_name.is_empty() { "default" } else { device_name }))?;

    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let rate = config.sample_rate();
    let channels = config.channels();
    let ring = get_ring(rings, label, rate, channels, cap_secs);

    let err_fn = |err| eprintln!("mic stream error: {}", err);
    let sample_format = config.sample_format();
    let cfg: cpal::StreamConfig = config.into();

    let stream = match sample_format {
        cpal::SampleFormat::F32 => device.build_input_stream(
            cfg.clone(),
            move |data: &[f32], _| ring.lock().unwrap().push(data),
            err_fn,
            None,
        ),
        cpal::SampleFormat::I16 => device.build_input_stream(
            cfg.clone(),
            move |data: &[i16], _| {
                let conv: Vec<f32> = data.iter().map(|&s| s as f32 / 32768.0).collect();
                ring.lock().unwrap().push(&conv);
            },
            err_fn,
            None,
        ),
        cpal::SampleFormat::U16 => device.build_input_stream(
            cfg.clone(),
            move |data: &[u16], _| {
                let conv: Vec<f32> = data.iter().map(|&s| (s as f32 - 32768.0) / 32768.0).collect();
                ring.lock().unwrap().push(&conv);
            },
            err_fn,
            None,
        ),
        other => {
            return Err(format!("unsupported mic sample format: {}", other));
        }
    }
    .map_err(|e| e.to_string())?;

    stream.play().map_err(|e| {
        crate::diag::log(&format!("mic stream failed to start: {}", e));
        e.to_string()
    })?;
    crate::diag::log(&format!("mic stream running: {} Hz, {} ch", rate, channels));

    let mut streams = Vec::new();
    streams.push(stream);
    while !stop.load(Ordering::SeqCst) {
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    drop(streams);
    Ok(())
}
