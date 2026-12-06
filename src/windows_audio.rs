use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use wasapi::{AudioClient, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

use crate::audio::Rings;

fn sample_type_to_f32(bytes: &[u8], bits: u16, sub: SampleType) -> Vec<f32> {
    match (bits, sub) {
        (32, SampleType::Float) => bytes
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect(),
        (16, _) => bytes
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect(),
        (24, _) => bytes
            .chunks_exact(3)
            .map(|c| {
                let v = ((c[2] as i32) << 24 | (c[1] as i32) << 16 | (c[0] as i32) << 8) >> 8;
                v as f32 / 8_388_608.0
            })
            .collect(),
        (32, _) => bytes
            .chunks_exact(4)
            .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32 / 2_147_483_648.0)
            .collect(),
        _ => Vec::new(),
    }
}

fn subformat_of(format: &WaveFormat) -> SampleType {
    format.get_subformat().unwrap_or(SampleType::Int)
}

pub fn loopback_loop(
    stop: Arc<AtomicBool>,
    rings: Rings,
    device_name: Option<String>,
    label: &'static str,
    cap_secs: u32,
    app_process: Option<String>,
) {
    while !stop.load(Ordering::SeqCst) {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            if let Some(app) = &app_process {
                if let Some(pid) = crate::apps::pid_for_app(app) {
                    run_loopback(&stop, &rings, None, label, cap_secs, Some(pid))
                } else {
                    Err(format!("process '{}' not running", app))
                }
            } else {
                run_loopback(&stop, &rings, device_name.clone(), label, cap_secs, None)
            }
        }));
        match result {
            Ok(Ok(())) => break,
            Ok(Err(e)) => {
                eprintln!("{} loopback error: {}", label, e);
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
            Err(_) => {
                eprintln!("{} loopback panicked", label);
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
}

fn run_loopback(
    stop: &Arc<AtomicBool>,
    rings: &Rings,
    device_name: Option<String>,
    label: &'static str,
    cap_secs: u32,
    pid: Option<u32>,
) -> Result<(), String> {
    if !wasapi::initialize_mta().is_ok() {
        return Err("com init failed".into());
    }

    let mut client: AudioClient = match pid {
        Some(pid) => AudioClient::new_application_loopback_client(pid, true)
            .map_err(|e| format!("app loopback: {}", e))?,
        None => match &device_name {
            Some(name) => DeviceEnumerator::new()
                .and_then(|e| e.get_device_collection(Direction::Render))
                .and_then(|c| c.get_device_with_name(name))
                .and_then(|d| d.get_iaudioclient())
                .map_err(|e| format!("device '{}': {}", name, e))?,
            None => AudioClient::new_default_device_client(Direction::Render)
                .map_err(|e| format!("default render: {}", e))?,
        },
    };

    let format = client.get_mixformat().map_err(|e| e.to_string())?;
    let period = client
        .get_device_period()
        .map_err(|e| e.to_string())?
        .0;
    client
        .initialize_client(
            &format,
            Direction::Capture,
            StreamMode::EventsShared {
                autoconvert: true,
                buffer_duration_hns: period,
            },
            None,
        )
        .map_err(|e| format!("init: {}", e))?;

    let _handle = client.set_get_eventhandle().map_err(|e| e.to_string())?;
    let capture = client.get_audiocaptureclient().map_err(|e| e.to_string())?;
    client.start_stream().map_err(|e| e.to_string())?;

    let blockalign = format.get_blockalign() as usize;
    let rate = format.get_samplespersec();
    let channels = format.get_nchannels();
    let bits = format.get_bitspersample();
    let sub = subformat_of(&format);
    let ring = crate::audio::get_ring_shared(rings, label, rate, channels, cap_secs);

    let mut pending: VecDeque<u8> = VecDeque::new();

    loop {
        if stop.load(Ordering::SeqCst) {
            let _ = client.stop_stream();
            return Ok(());
        }
        if _handle.wait_for_event(1000).is_err() {
            continue;
        }
        loop {
            let Some(frames) = capture
                .get_next_packet_size()
                .map_err(|e| e.to_string())?
            else {
                break;
            };
            if frames == 0 {
                break;
            }
            let want = frames as usize * blockalign;
            pending.resize(want.max(pending.len()), 0);
            let (read, _info) = capture
                .read_from_device(&mut pending.make_contiguous()[..want])
                .map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            let avail = read as usize * blockalign;
            let samples = sample_type_to_f32(&pending.make_contiguous()[..avail], bits, sub);
            ring.lock().unwrap().push(&samples);
        }
    }
}
