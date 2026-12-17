//! The window icon (taskbar, Alt+Tab). The executable's own icon is embedded by build.rs; this is
//! the same artwork for the window itself, which eframe would otherwise give its default icon.

use eframe::egui::IconData;

const PNG: &[u8] = include_bytes!("../../../../assets/brand/lucis-rover-256.png");

pub(crate) fn app_icon() -> Option<IconData> {
    let image = image::load_from_memory_with_format(PNG, image::ImageFormat::Png)
        .ok()?
        .into_rgba8();
    Some(IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_window_icon_decodes() {
        let icon = super::app_icon().expect("the embedded icon is a valid PNG");
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
