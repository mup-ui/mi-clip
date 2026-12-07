use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub struct Tray {
    pub show_id: String,
    pub clip_id: String,
    pub pause_id: String,
    pub quit_id: String,
    pause_item: Option<MenuItem>,
    /// linux only: the pause label is applied on the tray's gtk thread
    pending_pause_text: Option<Arc<Mutex<Option<String>>>>,
    _tray: Option<TrayIcon>,
}

impl Tray {
    pub fn set_pause_text(&self, text: &str) {
        if let Some(item) = &self.pause_item {
            item.set_text(text);
        }
        if let Some(pending) = &self.pending_pause_text {
            *pending.lock().unwrap() = Some(text.to_string());
        }
    }
}

struct MenuIds {
    show_id: String,
    clip_id: String,
    pause_id: String,
    quit_id: String,
}

fn build_menu() -> (Menu, MenuIds, MenuItem) {
    let show_item = MenuItem::new("Show miclip", true, None);
    let clip_item = MenuItem::new("Clip now", true, None);
    let pause_item = MenuItem::new("Pause buffer", true, None);
    let quit_item = MenuItem::new("Quit miclip", true, None);
    let menu = Menu::new();
    menu.append(&show_item).ok();
    menu.append(&clip_item).ok();
    menu.append(&pause_item).ok();
    menu.append(&quit_item).ok();
    (
        menu,
        MenuIds {
            show_id: show_item.id().0.clone(),
            clip_id: clip_item.id().0.clone(),
            pause_id: pause_item.id().0.clone(),
            quit_id: quit_item.id().0.clone(),
        },
        pause_item,
    )
}

#[cfg(not(target_os = "linux"))]
pub fn create(icon: tray_icon::Icon) -> Result<Tray, Box<dyn std::error::Error>> {
    let (menu, ids, pause_item) = build_menu();
    let tray = TrayIconBuilder::new()
        .with_tooltip("miclip")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    Ok(Tray {
        show_id: ids.show_id,
        clip_id: ids.clip_id,
        pause_id: ids.pause_id,
        quit_id: ids.quit_id,
        pause_item: Some(pause_item),
        pending_pause_text: None,
        _tray: Some(tray),
    })
}

// appindicator needs a gtk event loop running on the thread that owns the
// tray icon, so the tray gets its own thread and the app talks to it through
// the global menu event receivers and a little channel for the pause label.
// left click to open the window does not exist on appindicator, the menu is
// the only way in on linux.
#[cfg(target_os = "linux")]
pub fn create(icon: tray_icon::Icon) -> Result<Tray, Box<dyn std::error::Error>> {
    use std::sync::mpsc;
    use std::time::Duration;

    let (tx, rx) = mpsc::channel::<Result<MenuIds, String>>();
    let pending = Arc::new(Mutex::new(None::<String>));
    let pending_in_thread = pending.clone();

    std::thread::spawn(move || {
        if gtk::init().is_err() {
            let _ = tx.send(Err("gtk init failed".into()));
            return;
        }
        let (menu, ids, pause_item) = build_menu();
        let built = TrayIconBuilder::new()
            .with_tooltip("miclip")
            .with_icon(icon)
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .build();
        match built {
            Ok(tray) => {
                let _ = tx.send(Ok(ids));
                // keep the tray and the pause item alive for the whole run
                let mut applied = String::new();
                loop {
                    gtk::main_iteration_do(false);
                    if let Some(text) = pending_in_thread.lock().unwrap().take() {
                        if text != applied {
                            pause_item.set_text(text.clone());
                            applied = text;
                        }
                    }
                    std::thread::sleep(Duration::from_millis(15));
                }
            }
            Err(e) => {
                let _ = tx.send(Err(e.to_string()));
            }
        }
    });

    let ids = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "tray thread stopped".to_string())??;

    Ok(Tray {
        show_id: ids.show_id,
        clip_id: ids.clip_id,
        pause_id: ids.pause_id,
        quit_id: ids.quit_id,
        pause_item: None,
        pending_pause_text: Some(pending),
        _tray: None,
    })
}

pub enum TrayMsg {
    MenuId(String),
    LeftClick,
}

pub fn poll() -> Option<TrayMsg> {
    if let Ok(ev) = MenuEvent::receiver().try_recv() {
        return Some(TrayMsg::MenuId(ev.id.0.clone()));
    }
    if let Ok(ev) = TrayIconEvent::receiver().try_recv() {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } = ev
        {
            return Some(TrayMsg::LeftClick);
        }
    }
    None
}
