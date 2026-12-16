use super::*;
use std::os::windows::ffi::OsStringExt;

struct Drives {
    mask: Result<u32, i32>,
    kind: u32,
    volume_error: Option<i32>,
    space_error: Option<i32>,
    cancel_on_volume: Option<CancelToken>,
    calls: Vec<&'static str>,
}

impl Default for Drives {
    fn default() -> Self {
        Self {
            mask: Ok((1 << 2) | (1 << 3) | (1 << 4)),
            kind: 3,
            volume_error: None,
            space_error: None,
            cancel_on_volume: None,
            calls: Vec::new(),
        }
    }
}

impl DriveSource for Drives {
    fn mask(&mut self) -> io::Result<u32> {
        self.calls.push("mask");
        self.mask.map_err(io::Error::from_raw_os_error)
    }

    fn kind(&mut self, _: &Path) -> u32 {
        self.calls.push("kind");
        self.kind
    }

    fn volume(&mut self, root: &Path) -> io::Result<(String, String)> {
        self.calls.push("volume");
        if let Some(cancel) = &self.cancel_on_volume {
            cancel.cancel();
        }
        if root == Path::new(r"C:\")
            && let Some(code) = self.volume_error
        {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok((format!("Disk {root:?}"), "NTFS".into()))
    }

    fn space(&mut self, root: &Path) -> io::Result<(u64, u64)> {
        self.calls.push("space");
        if root == Path::new(r"C:\")
            && let Some(code) = self.space_error
        {
            return Err(io::Error::from_raw_os_error(code));
        }
        Ok((10, 100))
    }
}

#[test]
fn drive_failures_keep_readable_facts_and_siblings() {
    let mut source = Drives {
        volume_error: Some(5),
        space_error: Some(32),
        ..Drives::default()
    };
    let report = collect_drives(&CancelToken::default(), &mut source);
    assert_eq!(report.items.len(), 3);
    assert_eq!(report.items[0].root, Path::new(r"C:\"));
    assert_eq!(report.items[0].kind, DriveKind::Fixed);
    assert!(report.items[0].label.is_empty());
    assert!(report.items[0].space.is_none());
    assert_eq!(report.items[1].filesystem, "NTFS");
    assert_eq!(report.items[2].space, Some((10, 100)));
    assert_eq!(report.errors.len(), 2);
    assert!(report.errors[0].contains("inspect C:"));
    assert!(report.errors[1].contains("free space for C:"));
    assert!(!report.cancelled);

    source.mask = Err(5);
    source.calls.clear();
    let report = collect_drives(&CancelToken::default(), &mut source);
    assert!(report.items.is_empty());
    assert!(report.errors[0].contains("enumerate drive letters"));
    assert_eq!(source.calls, ["mask"]);
}

#[test]
fn empty_optical_or_removable_media_is_not_an_access_failure() {
    for kind in [2, 5, 3] {
        let mut source = Drives {
            mask: Ok(1 << 2),
            kind,
            volume_error: Some(ERROR_NOT_READY.0 as i32),
            space_error: Some(ERROR_NO_MEDIA_IN_DRIVE.0 as i32),
            ..Drives::default()
        };
        let report = collect_drives(&CancelToken::default(), &mut source);
        assert_eq!(report.items.len(), 1);
        assert!(report.items[0].space.is_none());
        assert_eq!(report.errors.is_empty(), kind != 3);
    }
}

#[test]
fn drive_cancellation_prevents_following_native_calls() {
    let cancel = CancelToken::default();
    let mut source = Drives {
        cancel_on_volume: Some(cancel.clone()),
        ..Drives::default()
    };
    let report = collect_drives(&cancel, &mut source);
    assert!(report.cancelled);
    assert_eq!(source.calls, ["mask", "kind", "volume"]);
    source.calls.clear();
    let report = collect_drives(&cancel, &mut source);
    assert!(report.cancelled && source.calls.is_empty());
}

fn registered(names: impl IntoIterator<Item = OsString>) -> Discovery<OsString> {
    Discovery {
        items: names.into_iter().collect(),
        ..Discovery::default()
    }
}

#[test]
fn wsl_union_retains_native_names_partial_errors_and_readable_siblings() {
    let first = OsString::from_wide(&[0xd800, b'x' as u16]);
    let other = OsString::from_wide(&[0xd801, b'x' as u16]);
    let display = OsString::from_wide(&[0xfffd, b'x' as u16]);
    let mut known = registered([
        first.clone(),
        other.clone(),
        display.clone(),
        "UBUNTU".into(),
        "\u{df}".into(),
        "\u{1e9e}".into(),
    ]);
    known.error("a registration couldn't be read".into());
    let report = collect_wsl(&CancelToken::default(), known, || {
        Ok([
            Ok(first.clone()),
            Ok("ubuntu".into()),
            Err(io::Error::from_raw_os_error(5)),
            Ok("Debian".into()),
            Ok("\u{df}".into()),
        ]
        .into_iter())
    });
    assert_eq!(report.items.len(), 7);
    for name in [first, other, display] {
        let mut expected = OsString::from(WSL_ROOT);
        expected.push(name);
        assert!(report.items.contains(&PathBuf::from(expected)));
    }
    assert!(
        report
            .items
            .contains(&PathBuf::from(r"\\wsl.localhost\Debian"))
    );
    assert_eq!(report.errors.len(), 2);
    assert!(report.errors[0].contains("registration"));
    assert!(report.errors[1].contains("running WSL"));
    assert!(!report.cancelled);
}

#[test]
fn invalid_distribution_names_cannot_escape_or_truncate_share_roots() {
    let names = [
        "Ubuntu",
        "",
        ".",
        "..",
        r"Ubuntu\..\victim",
        r"C:alias",
        r"\absolute",
        "Ubuntu/child",
        "Ubuntu\0alias",
    ];
    let report = collect_wsl(
        &CancelToken::default(),
        registered(names.map(OsString::from)),
        || Ok(std::iter::empty()),
    );
    assert_eq!(report.items, [Path::new(r"\\wsl.localhost\Ubuntu")]);
    assert_eq!(report.errors.len(), names.len() - 1);
    assert!(
        report
            .errors
            .iter()
            .all(|error| error.contains("invalid share name"))
    );
}

#[test]
fn optional_wsl_absence_differs_from_failed_enumeration() {
    for code in [2, 3, 53, 64, 67, 1203, 5] {
        let report = collect_wsl(
            &CancelToken::default(),
            registered(["Ubuntu".into()]),
            || Err::<std::iter::Empty<io::Result<OsString>>, _>(io::Error::from_raw_os_error(code)),
        );
        assert_eq!(report.items, [Path::new(r"\\wsl.localhost\Ubuntu")]);
        assert_eq!(report.errors.is_empty(), code != 5);
    }
}

#[test]
fn running_wsl_reads_and_error_retention_are_bounded() {
    let mut reads = 0;
    let report = collect_wsl(&CancelToken::default(), Discovery::default(), || {
        Ok(std::iter::repeat_with(|| {
            reads += 1;
            Err(io::Error::from_raw_os_error(5))
        }))
    });
    assert_eq!(reads, MAX_ENTRIES + 1);
    assert!(report.items.is_empty());
    assert_eq!(report.errors.len(), MAX_DIAGNOSTICS + 1);
    assert!(report.errors.last().unwrap().contains("omitted"));

    let report = collect_wsl(
        &CancelToken::default(),
        registered(["Ubuntu".into()]),
        || {
            Ok(std::iter::once(Ok(OsString::from(
                "a".repeat(MAX_NAME_BYTES),
            ))))
        },
    );
    assert_eq!(report.items, [Path::new(r"\\wsl.localhost\Ubuntu")]);
    assert!(report.errors[0].contains("8 MiB"));
}

#[test]
fn cancelled_wsl_discovery_does_not_start_another_source() {
    let cancel = CancelToken::default();
    cancel.cancel();
    let report = collect_wsl(
        &cancel,
        registered(["Ubuntu".into()]),
        || -> io::Result<std::iter::Empty<io::Result<OsString>>> {
            panic!("running WSL discovery must not start after cancellation")
        },
    );
    assert!(report.cancelled);
    assert_eq!(report.items, [Path::new(r"\\wsl.localhost\Ubuntu")]);
}
