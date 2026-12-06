use image::ImageFormat;

pub const ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

pub struct IconRgba {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub fn load() -> Option<IconRgba> {
    let img = image::load_from_memory_with_format(ICON_PNG, ImageFormat::Png).ok()?;
    let rgba = img.to_rgba8();
    Some(IconRgba {
        width: rgba.width(),
        height: rgba.height(),
        rgba: rgba.into_raw(),
    })
}

pub fn load_tray_icon() -> Option<tray_icon::Icon> {
    let ic = load()?;
    tray_icon::Icon::from_rgba(ic.rgba, ic.width, ic.height).ok()
}
