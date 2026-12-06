use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

pub struct Tray {
    pub show_id: String,
    pub clip_id: String,
    pub pause_id: String,
    pub quit_id: String,
    pub pause_item: MenuItem,
    _tray: TrayIcon,
}

pub fn create(icon: tray_icon::Icon) -> Result<Tray, Box<dyn std::error::Error>> {
    let show_item = MenuItem::new("Show miclip", true, None);
    let clip_item = MenuItem::new("Clip now", true, None);
    let pause_item = MenuItem::new("Pause buffer", true, None);
    let quit_item = MenuItem::new("Quit miclip", true, None);
    let menu = Menu::new();
    menu.append(&show_item)?;
    menu.append(&clip_item)?;
    menu.append(&pause_item)?;
    menu.append(&quit_item)?;

    let tray = TrayIconBuilder::new()
        .with_tooltip("miclip")
        .with_icon(icon)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()?;

    Ok(Tray {
        show_id: show_item.id().0.clone(),
        clip_id: clip_item.id().0.clone(),
        pause_id: pause_item.id().0.clone(),
        quit_id: quit_item.id().0.clone(),
        pause_item,
        _tray: tray,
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
