use super::*;
use std::{
    fs,
    io::{Seek, Write},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
    path::PathBuf,
};

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "lucis-rover-cloud-key-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn conf(&self) -> PathBuf {
        self.0.join(super::super::CONF)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for name in [
            super::super::CONF,
            "cloud-rclone.conf.unreadable",
            "native",
            "native. ",
        ] {
            let path = self.0.join(name);
            match osfs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => panic!("Couldn't clean owned cloud-key fixture: {error}"),
            }
        }
        fs::remove_dir(&self.0).unwrap();
    }
}

#[derive(Default)]
struct Store {
    key: Option<Vec<u8>>,
    read_error: Option<io::ErrorKind>,
    random_error: bool,
    write_error: bool,
    reads: usize,
    randoms: usize,
    writes: usize,
    before_write: Option<Box<dyn FnOnce()>>,
}

impl Store {
    fn existing() -> Self {
        Self {
            key: Some(vec![b'a'; 64]),
            ..Self::default()
        }
    }
}

impl KeyStore for Store {
    fn read(&mut self) -> io::Result<Option<Vec<u8>>> {
        self.reads += 1;
        if let Some(kind) = self.read_error {
            return Err(io::Error::new(kind, "injected credential-read failure"));
        }
        Ok(self.key.clone())
    }

    fn random(&mut self) -> io::Result<[u8; 32]> {
        self.randoms += 1;
        if self.random_error {
            return Err(io::Error::other("injected secure-random failure"));
        }
        Ok([0x42; 32])
    }

    fn write(&mut self, key: &[u8]) -> io::Result<()> {
        self.writes += 1;
        if let Some(hook) = self.before_write.take() {
            hook();
        }
        self.key = Some(key.to_vec());
        if self.write_error {
            return Err(io::Error::other("injected late credential-write failure"));
        }
        Ok(())
    }
}

fn bytes(encrypted: bool) -> Vec<u8> {
    if encrypted {
        [
            ENCRYPTED_HEADER,
            b"\nRCLONE_ENCRYPT_V0:\nfixture-ciphertext\n",
        ]
        .concat()
    } else {
        b"[fixture]\ntype = sftp\nhost = example.invalid\n".to_vec()
    }
}

#[test]
fn read_only_key_lookup_never_initializes_encrypts_or_replaces_configuration_or_credentials() {
    let fixture = Fixture::new();
    let mut store = Store::existing();
    assert!(existing_key_with(&fixture.conf(), &mut store).is_err());
    assert!(!fixture.conf().exists());
    assert_eq!((store.reads, store.randoms, store.writes), (0, 0, 0));
    for data in [Vec::new(), bytes(false)] {
        fs::write(fixture.conf(), &data).unwrap();
        assert!(existing_key_with(&fixture.conf(), &mut store).is_err());
        assert_eq!(fs::read(fixture.conf()).unwrap(), data);
        assert_eq!((store.reads, store.randoms, store.writes), (0, 0, 0));
    }
    let encrypted = bytes(true);
    fs::write(fixture.conf(), &encrypted).unwrap();
    for mut store in [
        Store::default(),
        Store {
            key: Some(vec![b'x'; 64]),
            ..Store::default()
        },
        Store {
            read_error: Some(io::ErrorKind::PermissionDenied),
            ..Store::default()
        },
    ] {
        assert!(existing_key_with(&fixture.conf(), &mut store).is_err());
        assert_eq!((store.reads, store.randoms, store.writes), (1, 0, 0));
        assert_eq!(fs::read(fixture.conf()).unwrap(), encrypted);
    }
    assert_eq!(
        existing_key_with(&fixture.conf(), &mut store).unwrap(),
        "a".repeat(64)
    );
    assert_eq!((store.reads, store.randoms, store.writes), (1, 0, 0));
    assert_eq!(fs::read(fixture.conf()).unwrap(), encrypted);
}

#[test]
fn encryption_exit_alone_cannot_confirm_missing_empty_or_plain_configuration() {
    let fixture = Fixture::new();
    assert!(confirm_encrypted(&fixture.conf()).is_err());
    for data in [Vec::new(), bytes(false)] {
        fs::write(fixture.conf(), &data).unwrap();
        assert!(confirm_encrypted(&fixture.conf()).is_err());
        assert_eq!(fs::read(fixture.conf()).unwrap(), data);
    }
    fs::write(fixture.conf(), bytes(true)).unwrap();
    confirm_encrypted(&fixture.conf()).unwrap();
}

#[test]
fn missing_or_unavailable_keys_preserve_plain_and_encrypted_configs_and_old_recovery_files() {
    for encrypted in [false, true] {
        for unavailable in [None, Some(io::ErrorKind::PermissionDenied)] {
            let fixture = Fixture::new();
            let path = fixture.conf();
            let original = bytes(encrypted);
            fs::write(&path, &original).unwrap();
            let recovery = fixture.0.join("cloud-rclone.conf.unreadable");
            fs::write(&recovery, b"previous recovery copy").unwrap();
            let mut store = Store {
                read_error: unavailable,
                ..Store::default()
            };
            let error = prepare_with(&path, &mut store).err().unwrap();
            assert!(
                error.contains(if unavailable.is_some() {
                    "Couldn't read"
                } else {
                    "key is missing"
                }),
                "{error}"
            );
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::read(&recovery).unwrap(), b"previous recovery copy");
            assert_eq!((store.reads, store.randoms, store.writes), (1, 0, 0));
        }
    }
}

#[test]
fn corrupt_credentials_never_generate_replacement_keys_even_for_empty_configs() {
    for key in [
        Vec::new(),
        vec![0xff; 64],
        vec![b'x'; 64],
        [vec![b'a'; 63], vec![0]].concat(),
    ] {
        let fixture = Fixture::new();
        fs::write(fixture.conf(), b"").unwrap();
        let mut store = Store {
            key: Some(key.clone()),
            ..Store::default()
        };
        assert!(prepare_with(&fixture.conf(), &mut store).is_err());
        assert_eq!(store.key, Some(key));
        assert_eq!((store.randoms, store.writes), (0, 0));
        assert!(fs::read(fixture.conf()).unwrap().is_empty());
    }
}

#[test]
fn randomness_and_late_credential_write_failures_leave_configuration_absent_without_replay() {
    let fixture = Fixture::new();
    let mut store = Store {
        random_error: true,
        ..Store::default()
    };
    let error = prepare_with(&fixture.conf(), &mut store).err().unwrap();
    assert!(error.contains("securely generate"), "{error}");
    assert_eq!((store.randoms, store.writes), (1, 0));
    assert!(!fixture.conf().exists());

    store.random_error = false;
    store.write_error = true;
    let error = prepare_with(&fixture.conf(), &mut store).err().unwrap();
    assert!(error.contains("may have taken effect"), "{error}");
    assert_eq!((store.randoms, store.writes), (2, 1));
    assert!(!fixture.conf().exists());
    let stored = store.key.clone().unwrap();

    store.write_error = false;
    let prepared = prepare_with(&fixture.conf(), &mut store).unwrap();
    assert_eq!(prepared.key.as_bytes(), stored);
    assert_eq!((store.randoms, store.writes), (2, 1));
    assert!(!prepared.encrypted);
    assert!(fs::read(fixture.conf()).unwrap().is_empty());
}

#[test]
fn creation_never_truncates_a_competing_configuration_after_inspection() {
    let fixture = Fixture::new();
    let path = fixture.conf();
    let other = path.clone();
    let mut store = Store {
        before_write: Some(Box::new(move || {
            fs::write(&other, b"competing configuration").unwrap()
        })),
        ..Store::default()
    };
    let error = prepare_with(&path, &mut store).err().unwrap();
    assert!(error.contains("not overwritten"), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"competing configuration");
    assert_eq!((store.randoms, store.writes), (1, 1));
    assert!(store.key.is_some());
}

#[test]
fn fresh_empty_and_known_plain_configs_keep_the_key_and_require_encryption() {
    for existing in [false, true] {
        let fixture = Fixture::new();
        if existing {
            fs::write(fixture.conf(), b"").unwrap();
        }
        let mut store = Store::default();
        let prepared = prepare_with(&fixture.conf(), &mut store).unwrap();
        assert!(!prepared.encrypted);
        assert_eq!((store.randoms, store.writes), (1, 1));
        assert!(fs::read(fixture.conf()).unwrap().is_empty());
        let key = prepared.key;

        fs::write(fixture.conf(), bytes(false)).unwrap();
        let prepared = prepare_with(&fixture.conf(), &mut store).unwrap();
        assert!(!prepared.encrypted);
        assert_eq!(prepared.key, key);
        assert_eq!((store.randoms, store.writes), (1, 1));
        assert_eq!(fs::read(fixture.conf()).unwrap(), bytes(false));
    }
}

#[test]
fn inspection_errors_do_not_read_credentials_and_snapshots_exclude_competing_writes() {
    let fixture = Fixture::new();
    let path = fixture.conf();
    fs::write(&path, bytes(true)).unwrap();
    let locked = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let mut store = Store::existing();
    let error = prepare_with(&path, &mut store).err().unwrap();
    assert!(error.contains("Couldn't inspect"), "{error}");
    assert_eq!((store.reads, store.randoms, store.writes), (0, 0, 0));
    drop(locked);

    let snapshot = inspect(&path).unwrap();
    assert!(osfs::write(&path, b"replacement").is_err());
    assert!(fs::rename(&path, fixture.0.join("cloud-rclone.conf.unreadable")).is_err());
    drop(snapshot);
    assert_eq!(fs::read(path).unwrap(), bytes(true));
}

#[test]
fn existing_keys_and_bounded_native_config_headers_remain_compatible() {
    let fixture = Fixture::new();
    fs::write(fixture.0.join("native"), b"display alias").unwrap();
    for name in [super::super::CONF, "native. "] {
        let path = fixture.0.join(name);
        let original = bytes(true);
        {
            let mut file = osfs::create_new_guarded(&path).unwrap();
            file.write_all(&original).unwrap();
            file.write_all(&vec![b'x'; 1024 * 1024]).unwrap();
        }
        let mut snapshot = inspect(&path).unwrap();
        assert_eq!(
            snapshot._file.as_mut().unwrap().stream_position().unwrap(),
            ENCRYPTED_HEADER.len() as u64
        );
        drop(snapshot);
        let mut store = Store::existing();
        let prepared = prepare_with(&path, &mut store).unwrap();
        assert!(prepared.encrypted);
        assert_eq!(prepared.key.as_bytes(), store.key.as_deref().unwrap());
        assert_eq!((store.randoms, store.writes), (0, 0));
        assert_eq!(&osfs::read(&path).unwrap()[..original.len()], &original);
        assert_eq!(
            &fs::read(backend_path(&path).unwrap()).unwrap()[..original.len()],
            &original
        );
    }
    assert_eq!(
        fs::read(fixture.0.join("native")).unwrap(),
        b"display alias"
    );
}

#[test]
fn native_override_targets_do_not_fall_back_to_another_configurations_key() {
    let dir = OsString::from_wide(&[b'C' as u16, b':' as u16, b'\\' as u16, 0xd800, b'x' as u16]);
    let target: Vec<_> = target_for(Some(&dir)).encode_wide().collect();
    let expected: Vec<_> = OsStr::new(super::super::CRED_TARGET)
        .encode_wide()
        .chain([b'/' as u16])
        .chain(dir.encode_wide())
        .collect();
    assert_eq!(target, expected);
    assert_ne!(target, target_for(None).encode_wide().collect::<Vec<_>>());
    assert!(
        backend_path(Path::new(&dir))
            .unwrap_err()
            .contains("UTF-16")
    );
    assert!(backend_path(Path::new("owned\0alias")).is_err());
}

#[test]
fn all_external_cloud_paths_reject_unrepresentable_or_ambiguous_names() {
    let invalid = OsString::from_wide(&[b'C'.into(), b':'.into(), b'\\'.into(), 0xd800]);
    for role in [
        "the cloud cache path",
        "the rclone executable path",
        "the SFTP private-key path",
    ] {
        let error = external_path(Path::new(&invalid), role).unwrap_err();
        assert!(
            error.contains("invalid UTF-16") && error.contains(role),
            "{error}"
        );
        assert!(external_path(Path::new("owned\0alias"), role).is_err());
        assert!(
            external_path(Path::new("Q:ambiguous"), role)
                .unwrap_err()
                .contains("drive-relative")
        );
    }
}
