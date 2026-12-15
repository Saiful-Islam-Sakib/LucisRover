use super::*;
use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::Path,
};

#[test]
fn clipboard_preparation_rejects_embedded_nul_before_publication() {
    assert!(encode_files(&[PathBuf::from("C:\\original\0C:\\alias")]).is_err());
    assert!(encode_files(&[]).is_err());
    assert!(encode_files(&[PathBuf::from("relative")]).is_err());
    assert!(encode_files(&[PathBuf::from(format!("C:\\{}", "x".repeat(MAX_PATH_UNITS)))]).is_err());
}

#[test]
fn text_clipboard_encoding_is_bounded_utf16_and_nul_terminated() {
    let encoded = encode_text("Lucis Rover 🧭").unwrap();
    assert_eq!(decode_text(&encoded).unwrap(), "Lucis Rover 🧭");
    assert_eq!(encoded.last_chunk::<2>().unwrap(), &[0, 0]);
    assert!(encode_text("user\0token").is_err());
    assert!(encode_text(&"x".repeat(MAX_TEXT_BYTES / 2)).is_err());
}

#[test]
fn file_formats_keep_native_names_and_explicit_literal_identity() {
    let paths = vec![
        PathBuf::from(r"C:\ordinary\file.txt"),
        PathBuf::from(r"C:\literal.\space \file.txt"),
        PathBuf::from(r"\\?\UNC\server\share\native.txt"),
        Path::new(r"C:\owned").join(OsString::from_wide(&[0xd800, b'x' as u16])),
    ];
    let encoded = encode_files(&paths).unwrap();
    assert_eq!(
        decode_files(&encoded).unwrap(),
        paths
            .iter()
            .map(|path| lucis_rover_core::path::os_path(path))
            .collect::<Vec<_>>()
    );
    let display_alias = PathBuf::from(paths[3].to_string_lossy().as_ref());
    assert_ne!(decode_files(&encoded).unwrap()[3], display_alias);
    assert_eq!(
        decode_files(&encoded).unwrap()[1],
        Path::new(r"\\?\C:\literal.\space \file.txt")
    );
}

#[test]
fn malformed_file_headers_offsets_and_terminators_are_explicit_errors() {
    let valid = encode_files(&[PathBuf::from(r"C:\owned.txt")]).unwrap();
    let mut outside_allocation = valid.clone();
    outside_allocation[..4].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(decode_files(&outside_allocation).is_err());
    let mut before_header = valid.clone();
    before_header[..4].copy_from_slice(&4u32.to_le_bytes());
    assert!(decode_files(&before_header).is_err());
    let mut misaligned = valid.clone();
    misaligned[..4].copy_from_slice(&21u32.to_le_bytes());
    assert!(decode_files(&misaligned).is_err());
    assert!(decode_files(&valid[..valid.len() - 2]).is_err());
    assert!(decode_files(&valid[..DROPFILES_BYTES - 1]).is_err());
    let mut relative = valid;
    relative.splice(
        DROPFILES_BYTES..DROPFILES_BYTES + 6,
        "x".encode_utf16().flat_map(u16::to_le_bytes),
    );
    assert!(decode_files(&relative).is_err());
}

#[test]
fn ansi_file_lists_remain_supported_without_replacement_decoding() {
    let mut bytes = vec![0; DROPFILES_BYTES];
    bytes[..4].copy_from_slice(&(DROPFILES_BYTES as u32).to_le_bytes());
    bytes.extend(b"C:\\first.txt\0D:\\second.txt\0\0");
    assert_eq!(
        decode_files(&bytes).unwrap(),
        [
            PathBuf::from(r"C:\first.txt"),
            PathBuf::from(r"D:\second.txt")
        ]
    );
    bytes.pop();
    assert!(decode_files(&bytes).is_err());
}

#[test]
fn bounded_text_and_effects_reject_missing_terminators_and_lossy_terminal_paths() {
    let text = |value: &str| {
        value
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        decode_text(&text("hello \u{1f4c1}")).unwrap(),
        "hello \u{1f4c1}"
    );
    assert!(decode_text(&[b'x', 0]).is_err());
    assert!(decode_text(&[0, 0xd8, 0, 0]).is_err());
    assert!(decode_effect(&[2, 0, 0]).is_err());
    assert!(decode_effect(&2u32.to_le_bytes()).unwrap());
    assert!(!decode_effect(&3u32.to_le_bytes()).unwrap());
    assert_eq!(
        quoted_paths(&[PathBuf::from(r"C:\it's fine.txt")]).unwrap(),
        "'C:\\it''s fine.txt'"
    );
    assert!(quoted_paths(&[Path::new(r"C:\owned").join(OsString::from_wide(&[0xd800]))]).is_err());
}

#[test]
fn private_native_allocations_keep_bytes_and_unlock_after_bounded_read_failures() {
    let bytes = b"owned memory; not the real clipboard";
    let memory = Memory::new(bytes).unwrap();
    assert!(read_memory(memory.0, 4).is_err());
    let restored = read_memory(memory.0, MAX_BYTES).unwrap();
    assert_eq!(&restored[..bytes.len()], bytes);
    assert!(restored[bytes.len()..].iter().all(|&byte| byte == 0));
    assert!(Memory::new(&[]).is_err());
}

#[test]
fn partial_publication_keeps_only_successfully_transferred_native_allocations() {
    for fail_at in 0..=2 {
        let files = Memory::new(b"owned files").unwrap();
        let effect = Memory::new(&2u32.to_le_bytes()).unwrap();
        let mut transferred = Vec::new();
        let result = publish_formats(files, effect, 42, |format, memory| {
            if transferred.len() == fail_at {
                return Err("injected native publication failure".into());
            }
            transferred.push((format, memory));
            Ok(())
        });
        assert_eq!(result.is_ok(), fail_at == 2);
        assert_eq!(transferred.len(), fail_at);
        for (format, handle) in transferred {
            // The fake native recipient owns only handles whose publication returned success.
            let memory = Memory(handle);
            let restored = read_memory(memory.0, MAX_BYTES).unwrap();
            if format == CF_HDROP {
                assert!(restored.starts_with(b"owned files"));
            } else {
                assert!(decode_effect(&restored).unwrap());
            }
        }
    }
}

#[test]
fn a_panicking_publication_retains_confirmed_native_transfers() {
    let files = Memory::new(b"retained files").unwrap();
    let effect = Memory::new(&2u32.to_le_bytes()).unwrap();
    let mut transferred = None;
    assert!(
        catch_unwind(AssertUnwindSafe(|| {
            publish_formats(files, effect, 42, |_, memory| {
                if transferred.is_some() {
                    panic!("injected second publication panic");
                }
                transferred = Some(memory);
                Ok(())
            })
        }))
        .is_err()
    );
    let memory = Memory(transferred.unwrap());
    assert!(
        read_memory(memory.0, MAX_BYTES)
            .unwrap()
            .starts_with(b"retained files")
    );
}

#[test]
fn completed_cut_cannot_clear_a_newer_clipboard_and_reports_clear_failures() {
    assert!(
        !clear_if_current(Sequence(1), Sequence(2), || panic!(
            "New clipboard must not be cleared"
        ))
        .unwrap()
    );
    let mut cleared = 0;
    assert!(
        clear_if_current(Sequence(1), Sequence(1), || {
            cleared += 1;
            Ok(())
        })
        .unwrap()
    );
    assert_eq!(cleared, 1);
    assert_eq!(
        clear_if_current(Sequence(1), Sequence(1), || Err(
            "owned clear failure".into()
        )),
        Err("owned clear failure".into())
    );
}

#[test]
fn publication_owner_must_be_a_live_non_null_creating_thread_window() {
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_POPUP,
    };
    assert!(checked_owner(HWND::default()).is_err());
    // SAFETY: This test creates and destroys an invisible built-in window on this
    // thread. It neither registers it as the app window nor opens the clipboard.
    unsafe {
        let window = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("STATIC"),
            w!("LucisOwnedClipboardOwnerProbe"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(checked_owner(window).unwrap(), window);
        DestroyWindow(window).unwrap();
        assert!(checked_owner(window).is_err());
    }
}
