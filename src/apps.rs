use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

/// the part of a window that sticks out on its monitor, in pixels relative to
/// that monitor's top left. used to crop a whole monitor capture down to the
/// window so window capture never needs gdi (gdi grabs make the mouse flicker
/// on some machines, desktop duplication does not).
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Crop {
    pub monitor_index: usize,
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Crop {
    pub fn is_usable(&self) -> bool {
        self.width >= 16 && self.height >= 16
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct AppWindow {
    pub app: String,
    pub title: String,
    pub is_focused: bool,
    pub monitor_index: usize,
    pub crop: Option<Crop>,
}

pub fn xcap_monitors() -> Vec<MonitorInfo> {
    let mut out = Vec::new();
    let Ok(all) = xcap::Monitor::all() else {
        return out;
    };
    for (i, m) in all.into_iter().enumerate() {
        let name = m.name().unwrap_or_else(|_| format!("Display {}", i + 1));
        let is_primary = m.is_primary().unwrap_or(i == 0);
        out.push(MonitorInfo {
            index: i,
            name,
            x: m.x().unwrap_or(0),
            y: m.y().unwrap_or(0),
            width: m.width().unwrap_or(0),
            height: m.height().unwrap_or(0),
            is_primary,
        });
    }
    out
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;

    use windows::core::BOOL;
    use windows::core::PWSTR;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetForegroundWindow, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, IsWindowVisible,
    };

    use super::{AppWindow, MonitorInfo};

    pub fn monitors() -> Vec<MonitorInfo> {
        // EnumDisplayMonitors is fast and never hangs, unlike dxgi based
        // enumeration which can stall on hybrid gpu laptops and starve every
        // list in the app. it also matches ddagrab output_idx ordering.
        use windows::Win32::Foundation::{LPARAM, RECT};
        use windows::Win32::Graphics::Gdi::{
            EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFOEXW,
        };
        use windows::Win32::UI::WindowsAndMessaging::MONITORINFOF_PRIMARY;

        extern "system" fn monitor_cb(
            hmonitor: HMONITOR,
            _hdc: HDC,
            _rect: *mut RECT,
            lparam: LPARAM,
        ) -> BOOL {
            unsafe {
                let list = &*(lparam.0 as *const RefCell<Vec<MonitorInfo>>);
                let mut info = MONITORINFOEXW::default();
                info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(hmonitor, &mut info.monitorInfo).as_bool() {
                    let len = info
                        .szDevice
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(info.szDevice.len());
                    let name = String::from_utf16_lossy(&info.szDevice[..len]);
                    list.borrow_mut().push(MonitorInfo {
                        index: 0,
                        name,
                        x: info.monitorInfo.rcMonitor.left,
                        y: info.monitorInfo.rcMonitor.top,
                        width: (info.monitorInfo.rcMonitor.right
                            - info.monitorInfo.rcMonitor.left)
                            .max(0) as u32,
                        height: (info.monitorInfo.rcMonitor.bottom
                            - info.monitorInfo.rcMonitor.top)
                            .max(0) as u32,
                        is_primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0,
                    });
                }
            }
            BOOL(1)
        }

        let out: Box<RefCell<Vec<MonitorInfo>>> = Box::new(RefCell::new(Vec::new()));
        let ptr = Box::into_raw(out);
        unsafe {
            let _ = EnumDisplayMonitors(
                None,
                None,
                Some(monitor_cb),
                LPARAM(ptr as isize),
            );
        }
        let mut out = unsafe { Box::from_raw(ptr) }.into_inner();
        for (i, m) in out.iter_mut().enumerate() {
            m.index = i;
        }
        out
    }

    fn monitor_index_for_point(x: i32, y: i32, monitors: &[super::MonitorInfo]) -> usize {
        for (i, m) in monitors.iter().enumerate() {
            if x >= m.x
                && x < m.x + m.width as i32
                && y >= m.y
                && y < m.y + m.height as i32
            {
                return i;
            }
        }
        0
    }

    extern "system" fn collect_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let list = unsafe { &*(lparam.0 as *const RefCell<Vec<HWND>>) };
        list.borrow_mut().push(hwnd);
        BOOL(1)
    }

    fn top_level_hwnds() -> Vec<HWND> {
        let list: Box<RefCell<Vec<HWND>>> = Box::new(RefCell::new(Vec::new()));
        let ptr = Box::into_raw(list);
        unsafe {
            let _ = EnumWindows(Some(collect_cb), LPARAM(ptr as isize));
        }
        let list = unsafe { Box::from_raw(ptr) };
        list.into_inner()
    }

    fn window_title(hwnd: HWND) -> String {
        let mut buf = [0u16; 512];
        let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
        if len <= 0 {
            String::new()
        } else {
            String::from_utf16_lossy(&buf[..len as usize])
        }
    }

    fn process_info(hwnd: HWND) -> Option<(u32, String)> {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
        if pid == 0 {
            return None;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) };
        let handle = match handle {
            Ok(h) if !h.is_invalid() => h,
            _ => return Some((pid, String::new())),
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let name = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        };
        let exe = if name.is_ok() && len > 0 {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            std::path::Path::new(&full)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or(full)
        } else {
            String::new()
        };
        unsafe {
            let _ = CloseHandle(handle);
        }
        Some((pid, exe))
    }

    fn make_app_window(hwnd: HWND, focused: bool, monitors: &[super::MonitorInfo]) -> Option<AppWindow> {
        let title = window_title(hwnd);
        if title.trim().is_empty() {
            return None;
        }
        if !unsafe { IsWindowVisible(hwnd) }.as_bool() {
            return None;
        }
        let (_pid, app) = process_info(hwnd)?;
        if app.eq_ignore_ascii_case("miclip") {
            return None;
        }
        let mut rect = RECT::default();
        let got_rect = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
        let center = got_rect.then(|| ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2));
        let monitor_index = center
            .map(|(x, y)| monitor_index_for_point(x, y, monitors))
            .unwrap_or(0);
        let crop = if got_rect {
            crop_for_monitor(monitors.get(monitor_index), &rect, monitor_index)
        } else {
            None
        };
        Some(AppWindow {
            app,
            title,
            is_focused: focused,
            monitor_index,
            crop,
        })
    }

    fn crop_for_monitor(
        monitor: Option<&super::MonitorInfo>,
        rect: &RECT,
        monitor_index: usize,
    ) -> Option<super::Crop> {
        let m = monitor?;
        if m.width == 0 || m.height == 0 {
            return None;
        }
        let x = (rect.left - m.x).max(0) as u32;
        let y = (rect.top - m.y).max(0) as u32;
        let right = (rect.right - m.x).min(m.width as i32).max(0) as u32;
        let bottom = (rect.bottom - m.y).min(m.height as i32).max(0) as u32;
        if right <= x || bottom <= y {
            return None;
        }
        Some(super::Crop {
            monitor_index,
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }

    pub fn windows_list() -> Vec<AppWindow> {
        let t = std::time::Instant::now();
        let fg = unsafe { GetForegroundWindow() };
        let monitors = super::xcap_monitors();
        let mut out = Vec::new();
        for hwnd in top_level_hwnds() {
            if let Some(w) = make_app_window(hwnd, hwnd == fg, &monitors) {
                out.push(w);
            }
        }
        crate::diag::log(&format!(
            "windows list: {} windows in {}ms",
            out.len(),
            t.elapsed().as_millis()
        ));
        out
    }

    pub fn foreground() -> Option<AppWindow> {
        let hwnd = unsafe { GetForegroundWindow() };
        if hwnd.0.is_null() {
            return None;
        }
        let monitors = super::xcap_monitors();
        make_app_window(hwnd, true, &monitors)
    }

    pub fn pid_for_app(app: &str) -> Option<u32> {
        for hwnd in top_level_hwnds() {
            let Some((pid, exe)) = process_info(hwnd) else {
                continue;
            };
            if exe.eq_ignore_ascii_case(app) && pid != 0 {
                return Some(pid);
            }
        }
        None
    }
}

#[cfg(not(windows))]
mod imp {
    use super::{AppWindow, MonitorInfo};

    pub fn monitors() -> Vec<MonitorInfo> {
        super::xcap_monitors()
    }

    pub fn windows_list() -> Vec<AppWindow> {
        let mut out = Vec::new();
        let Ok(all) = xcap::Window::all() else {
            return out;
        };
        let all_monitors = xcap::Monitor::all().unwrap_or_default();
        for w in all {
            let Ok(app) = w.app_name() else { continue };
            if app.eq_ignore_ascii_case("miclip") {
                continue;
            }
            let Ok(title) = w.title() else { continue };
            if title.trim().is_empty() && app.trim().is_empty() {
                continue;
            }
            let monitor_index = w
                .current_monitor()
                .ok()
                .and_then(|m| m.id().ok())
                .and_then(|id| {
                    all_monitors
                        .iter()
                        .position(|m| m.id().map(|mid| mid == id).unwrap_or(false))
                })
                .unwrap_or(0);
            let is_focused = w.is_focused().unwrap_or(false);
            out.push(AppWindow {
                app,
                title,
                is_focused,
                monitor_index,
                crop: None,
            });
        }
        out
    }

    pub fn foreground() -> Option<AppWindow> {
        windows_list().into_iter().find(|w| w.is_focused)
    }

    pub fn pid_for_app(_app: &str) -> Option<u32> {
        None
    }
}

pub use imp::*;

/// file dialogs (rfd) need com initialized as apartment threaded on windows.
/// the main window thread gets that from winit, worker threads do not.
#[cfg(windows)]
pub fn init_com_sta() {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
}

#[cfg(not(windows))]
pub fn init_com_sta() {}

pub fn find_watch_rule<'a>(
    settings: &'a crate::settings::Settings,
    app: &str,
) -> Option<&'a crate::settings::WatchedApp> {
    settings
        .watched_apps
        .iter()
        .find(|w| w.name.eq_ignore_ascii_case(app))
}
