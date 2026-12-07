use eframe::egui::ColorImage;
use lucis_rover_platform::shell_images::{Alpha, Image};

pub(crate) fn color_image(image: Image) -> ColorImage {
    let (size, rgba, alpha) = image.into_parts();
    match alpha {
        Alpha::Premultiplied => ColorImage::from_rgba_premultiplied(size, &rgba),
        Alpha::Unmultiplied => ColorImage::from_rgba_unmultiplied(size, &rgba),
    }
}
