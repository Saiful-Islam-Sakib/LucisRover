use super::*;
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "lucis-shell-images-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(lucis_rover_core::path::os_path(&self.0)) {
            eprintln!(
                "Couldn't clean owned image fixture {}: {error}",
                self.0.display()
            );
        }
    }
}

fn bmp(rgb: [u8; 3]) -> Vec<u8> {
    let mut bytes = b"BM".to_vec();
    bytes.extend(70u32.to_le_bytes());
    bytes.extend([0; 4]);
    bytes.extend(54u32.to_le_bytes());
    bytes.extend(40u32.to_le_bytes());
    bytes.extend(2i32.to_le_bytes());
    bytes.extend(2i32.to_le_bytes());
    bytes.extend(1u16.to_le_bytes());
    bytes.extend(32u16.to_le_bytes());
    bytes.extend([0; 24]);
    for _ in 0..4 {
        bytes.extend([rgb[2], rgb[1], rgb[0], 0]);
    }
    bytes
}

#[test]
fn native_images_keep_ordinary_pixels_and_refuse_the_wrong_display_alias() {
    let temp = Temp::new();
    let selected = temp.0.join("native. ");
    let alias = temp.0.join("native");
    fs::create_dir(lucis_rover_core::path::os_path(&selected)).unwrap();
    fs::create_dir(&alias).unwrap();
    let selected = selected.join("sample.bmp");
    fs::write(
        lucis_rover_core::path::os_path(&selected),
        bmp([160, 80, 20]),
    )
    .unwrap();
    fs::write(alias.join("sample.bmp"), bmp([20, 80, 160])).unwrap();
    let ordinary = temp.0.join("ordinary.bmp");
    fs::write(&ordinary, bmp([160, 80, 20])).unwrap();

    let shell = ShellImages::new().unwrap();
    assert_eq!(
        shell.thumbnail_only(&selected, 32).err().unwrap().kind(),
        io::ErrorKind::Unsupported
    );
    assert_eq!(
        shell.file_icon(&selected).err().unwrap().kind(),
        io::ErrorKind::Unsupported
    );
    let image = shell
        .thumbnail_only(&ordinary, 32)
        .unwrap()
        .expect("Windows supports BMP thumbnails");
    let (size, rgba, alpha) = image.into_parts();
    assert_eq!(rgba.len(), size[0] * size[1] * 4);
    assert_eq!(alpha, Alpha::Premultiplied);
    assert!(
        rgba.as_chunks::<4>().0.contains(&[160, 80, 20, 255]),
        "ordinary thumbnail pixels must retain the original colour: {:?}",
        rgba.as_chunks::<4>().0.iter().take(8).collect::<Vec<_>>()
    );
    assert!(!rgba.as_chunks::<4>().0.contains(&[20, 80, 160, 255]));
    let extended = PathBuf::from(format!(r"\\?\{}", ordinary.display()));
    let image = shell.thumbnail_only(&extended, 32).unwrap().unwrap();
    assert_eq!(image.into_parts().1, rgba);
}

#[test]
fn shell_inputs_reject_nul_and_invalid_sizes_without_opening_an_alias() {
    let temp = Temp::new();
    let path = temp.0.join("sample.bmp");
    fs::write(&path, bmp([160, 80, 20])).unwrap();
    let shell = ShellImages::new().unwrap();
    let invalid = PathBuf::from(format!("{}\0ignored", path.display()));
    assert_eq!(
        shell.thumbnail_only(&invalid, 32).err().unwrap().kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        shell.file_icon(&invalid).err().unwrap().kind(),
        io::ErrorKind::InvalidInput
    );
    assert_eq!(
        shell.extension_icon("bmp\0ignored").err().unwrap().kind(),
        io::ErrorKind::InvalidInput
    );
    for size in [0, u32::MAX] {
        assert_eq!(
            shell.thumbnail(&path, size).err().unwrap().kind(),
            io::ErrorKind::InvalidInput
        );
    }
    let text = temp.0.join("no-thumbnail.txt");
    fs::write(&text, b"Owned file without a thumbnail handler.").unwrap();
    assert!(shell.thumbnail_only(&text, 32).unwrap().is_none());
}

#[test]
fn native_icon_pixels_and_allocation_guards_are_valid() {
    let shell = ShellImages::new().unwrap();
    let image = shell.extension_icon("txt").unwrap().unwrap();
    let (size, rgba, alpha) = image.into_parts();
    assert_eq!(alpha, Alpha::Unmultiplied);
    assert_eq!(rgba.len(), size[0] * size[1] * 4);
    assert!(rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0));
    for size in [
        [usize::MAX, 2],
        [1, usize::MAX],
        [0, 1],
        [1, 0],
        [4096, 4097],
    ] {
        assert!(Image::new(size, Vec::new(), Alpha::Premultiplied).is_err());
    }
    assert!(Image::new([2, 2], vec![0; 15], Alpha::Premultiplied).is_err());
}
