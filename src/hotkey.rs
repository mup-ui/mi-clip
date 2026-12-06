use std::str::FromStr;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use crate::settings::{Settings, TriggerMode};

const TAP_THRESHOLD_MS: u128 = 300;
const POLL_MS: u64 = 10;

// the global hotkey manager creates its hidden message window on whatever
// thread calls new(). windows only delivers WM_HOTKEY while that thread pumps
// its message queue, so without this the hotkey registers fine and then just
// never fires. this was the whole reason hotkeys looked dead on windows.
#[cfg(windows)]
fn pump_window_messages() {
    use windows::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, PeekMessageW, MSG, PM_REMOVE,
    };
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

#[cfg(not(windows))]
fn pump_window_messages() {}

pub enum HotkeyMsg {
    Set(String, Sender<Result<(), String>>),
}

#[derive(Clone)]
pub struct HotkeyHandle {
    pub tx: Sender<HotkeyMsg>,
}

fn normalize_token(tok: &str) -> String {
    let t = tok.trim();
    let chars: Vec<char> = t.chars().collect();
    if chars.len() == 1 {
        let c = chars[0];
        if c.is_ascii_alphabetic() {
            return format!("Key{}", c.to_ascii_uppercase());
        }
        if c.is_ascii_digit() {
            return format!("Digit{}", c);
        }
    }
    t.to_string()
}

pub fn parse_hotkey(s: &str) -> Result<HotKey, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err("hotkey is empty".into());
    }
    let spec = trimmed
        .split('+')
        .map(normalize_token)
        .collect::<Vec<_>>()
        .join("+");
    HotKey::from_str(&spec).map_err(|_| format!("invalid hotkey: {}", s))
}

pub fn clip_duration_for_event(
    settings: &Settings,
    event_state: HotKeyState,
    held_ms: u128,
) -> Option<f64> {
    match settings.trigger_mode {
        TriggerMode::Tap => {
            if event_state == HotKeyState::Pressed {
                Some(settings.buffer_secs as f64)
            } else {
                None
            }
        }
        TriggerMode::Hold => match event_state {
            HotKeyState::Pressed => None,
            HotKeyState::Released => {
                if held_ms < TAP_THRESHOLD_MS {
                    Some(settings.buffer_secs as f64)
                } else {
                    let total = settings.buffer_secs as f64 + held_ms as f64 / 1000.0;
                    Some(total.min(settings.max_clip_secs as f64))
                }
            }
        },
    }
}

pub fn spawn_thread(
    settings: Arc<Mutex<Settings>>,
    on_clip: impl Fn(f64) + Send + 'static,
) -> Result<HotkeyHandle, String> {
    let initial = settings.lock().unwrap().clone();
    let (tx, rx) = std::sync::mpsc::channel::<HotkeyMsg>();
    let (stx, srx) = std::sync::mpsc::channel::<Result<(), String>>();
    std::thread::spawn(move || {
        let manager = match GlobalHotKeyManager::new() {
            Ok(m) => m,
            Err(e) => {
                let _ = stx.send(Err(e.to_string()));
                return;
            }
        };
        let hotkey = match parse_hotkey(&initial.hotkey) {
            Ok(hk) => match manager.register(hk) {
                Ok(()) => {
                    let _ = stx.send(Ok(()));
                    hk
                }
                Err(e) => {
                    let _ = stx.send(Err(e.to_string()));
                    return;
                }
            },
            Err(e) => {
                let _ = stx.send(Err(e));
                return;
            }
        };

        let receiver = GlobalHotKeyEvent::receiver();
        let mut current = hotkey;
        let mut pressed_at: Option<Instant> = None;
        loop {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    HotkeyMsg::Set(spec, reply) => {
                        let result = parse_hotkey(&spec).and_then(|nk| {
                            let _ = manager.unregister(current);
                            match manager.register(nk) {
                                Ok(()) => {
                                    current = nk;
                                    Ok(())
                                }
                                Err(e) => {
                                    let _ = manager.register(current);
                                    Err(e.to_string())
                                }
                            }
                        });
                        let _ = reply.send(result);
                    }
                }
            }
            while let Ok(event) = receiver.try_recv() {
                if event.id != current.id {
                    continue;
                }                match event.state {
                    HotKeyState::Pressed => {
                        pressed_at = Some(Instant::now());
                        let snapshot = settings.lock().unwrap().clone();
                        if let Some(dur) =
                            clip_duration_for_event(&snapshot, HotKeyState::Pressed, 0)
                        {
                            crate::diag::log(&format!("hotkey pressed, clip {}s", dur));
                            on_clip(dur);
                        }
                    }
                    HotKeyState::Released => {
                        let held = pressed_at
                            .take()
                            .map(|t| t.elapsed().as_millis())
                            .unwrap_or(0);
                        let snapshot = settings.lock().unwrap().clone();
                        if let Some(dur) =
                            clip_duration_for_event(&snapshot, HotKeyState::Released, held)
                        {
                            crate::diag::log(&format!(
                                "hotkey released after {}ms, clip {}s",
                                held, dur
                            ));
                            on_clip(dur);
                        }
                    }
                }
            }
            pump_window_messages();
            std::thread::sleep(Duration::from_millis(POLL_MS));
        }
    });
    srx
        .recv_timeout(Duration::from_secs(3))
        .map_err(|_| "hotkey thread did not start".to_string())??;
    Ok(HotkeyHandle { tx })
}

pub fn set_hotkey(handle: &HotkeyHandle, spec: &str) -> Result<(), String> {
    let (rtx, rrx) = std::sync::mpsc::channel();
    handle
        .tx
        .send(HotkeyMsg::Set(spec.to_string(), rtx))
        .map_err(|_| "hotkey thread stopped".to_string())?;
    rrx
        .recv_timeout(Duration::from_secs(3))
        .map_err(|_| "hotkey thread did not reply".to_string())?
}
