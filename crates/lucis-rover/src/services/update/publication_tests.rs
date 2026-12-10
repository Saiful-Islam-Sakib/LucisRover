use super::*;
use ed25519_dalek::{Signer, SigningKey};
use lucis_rover_platform::fs::os_path;
use lucis_rover_services::updates::{LIFECYCLE_DOCUMENT, LIFECYCLE_FILE};
use std::io::{Cursor, Write};
use zip::{ZipWriter, write::SimpleFileOptions};

struct Fixture {
    root: PathBuf,
    layout: Layout,
    source: PathBuf,
    config: PathBuf,
    manifest: Manifest,
    public_key: String,
}

impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "lucis-update-publication-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&root).unwrap();
        let layout = Layout::new(root.join("install"));
        let source = root.join("source");
        let config = root.join("config");
        for directory in [layout.version_dir(VERSION), source.clone(), config.clone()] {
            fs::create_dir_all(&directory).unwrap();
        }
        fs::write(layout.version_exe(VERSION), b"owned running app").unwrap();
        fs::write(
            layout.root.join("versions.json"),
            format!(r#"{{"current":"{VERSION}","bad":[]}}"#),
        )
        .unwrap();
        fs::write(config.join("proof.json"), b" \n{\"owned\":\"settings\"}\t").unwrap();
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, body) in [
            (APP_EXE, b"owned new app\0\xff".as_slice()),
            ("lucis-rover-helper.exe", b"owned new helper".as_slice()),
            (LIFECYCLE_FILE, LIFECYCLE_DOCUMENT),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(body).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        fs::write(source.join("package.zip"), &bytes).unwrap();
        let key = SigningKey::from_bytes(&[7; 32]);
        let sha256 = hex(&Sha256::digest(&bytes));
        let manifest = Manifest {
            version: "2.0.0".into(),
            url: "package.zip".into(),
            signature: hex(&key
                .sign(lucis_rover_launcher::update_message("2.0.0", &sha256).as_bytes())
                .to_bytes()),
            sha256,
            ..Manifest::default()
        };
        fs::write(
            source.join(MANIFEST),
            serde_json::to_vec(&manifest).unwrap(),
        )
        .unwrap();
        Self {
            root,
            layout,
            source,
            config,
            manifest,
            public_key: hex(key.verifying_key().as_bytes()),
        }
    }

    fn install(&self) -> Result<(), String> {
        install_using(
            &self.layout,
            &self.manifest,
            &Base::Folder(self.source.clone()),
            &self.public_key,
            &|_| Ok(()),
            |layout| {
                snapshots::backup(&self.config, &layout.version_dir(VERSION).join(BACKUP))
                    .map_err(|error| error.to_string())
            },
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(os_path(&self.root)) {
            if std::thread::panicking() {
                eprintln!(
                    "Owned update fixture cleanup failed at {}: {error}",
                    self.root.display()
                );
            } else {
                panic!(
                    "Owned update fixture cleanup failed at {}: {error}",
                    self.root.display()
                );
            }
        }
    }
}

#[test]
fn existing_version_contents_are_never_replaced_or_claimed_by_installation() {
    let fixture = Fixture::new();
    let destination = fixture.layout.version_dir(&fixture.manifest.version);
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join(APP_EXE), b"previous application").unwrap();
    fs::write(destination.join("foreign.txt"), b"foreign contents").unwrap();
    let before = fs::read(fixture.layout.root.join("versions.json")).unwrap();
    let result = fixture.install();
    assert_eq!(
        fs::read(destination.join("foreign.txt")).ok(),
        Some(b"foreign contents".to_vec()),
        "Installation replaced a pre-existing version: {result:?}"
    );
    assert!(result.unwrap_err().contains("already"));
    assert_eq!(
        fs::read(destination.join(APP_EXE)).unwrap(),
        b"previous application"
    );
    assert_eq!(
        fs::read(fixture.layout.root.join("versions.json")).unwrap(),
        before
    );
    assert!(!fixture.layout.root.join("downloads").exists());
    assert!(!fixture.layout.root.join("update-artifacts.json").exists());
}

#[test]
fn installation_preserves_foreign_downloads_and_partial_folders_and_publishes_receipts() {
    let fixture = Fixture::new();
    let downloads = fixture.layout.root.join("downloads");
    let partial = fixture
        .layout
        .app_dir()
        .join(format!("{}.partial", fixture.manifest.version));
    fs::create_dir(&downloads).unwrap();
    fs::create_dir(&partial).unwrap();
    let download = downloads.join(format!("lucis-rover-{}.zip", fixture.manifest.version));
    fs::write(&download, b"foreign download").unwrap();
    fs::write(partial.join("proof"), b"foreign staging data").unwrap();
    fixture.install().unwrap();
    assert_eq!(fs::read(&download).unwrap(), b"foreign download");
    assert_eq!(
        fs::read(partial.join("proof")).unwrap(),
        b"foreign staging data"
    );
    assert_eq!(
        fs::read(fixture.layout.version_exe(&fixture.manifest.version)).unwrap(),
        b"owned new app\0\xff"
    );
    assert_eq!(
        fixture.layout.load().unwrap().state().current.as_deref(),
        Some(fixture.manifest.version.as_str())
    );
    assert!(fixture.layout.root.join("update-artifacts.json").is_file());
    assert!(snapshots::has_backup(&fixture.layout.version_dir(VERSION).join(BACKUP)).unwrap());
    drop(
        lucis_rover_services::updates::use_version(&fixture.layout.root, &fixture.manifest.version)
            .unwrap(),
    );
}

#[test]
fn rejected_signatures_and_failed_backups_never_change_version_selection() {
    let mut fixture = Fixture::new();
    let before = fs::read(fixture.layout.root.join("versions.json")).unwrap();
    let signature = fixture.manifest.signature.clone();
    fixture.manifest.signature = "00".repeat(64);
    assert!(fixture.install().unwrap_err().contains("signature"));
    assert!(
        !fixture
            .layout
            .version_dir(&fixture.manifest.version)
            .exists()
    );
    assert!(!fixture.layout.root.join("update-artifacts.json").exists());
    fixture.manifest.signature = signature;
    let error = install_using(
        &fixture.layout,
        &fixture.manifest,
        &Base::Folder(fixture.source.clone()),
        &fixture.public_key,
        &|_| Ok(()),
        |_| Err("owned backup failure".into()),
    )
    .unwrap_err();
    assert!(error.contains("published but not selected") && error.contains("owned backup failure"));
    assert_eq!(
        fs::read(fixture.layout.root.join("versions.json")).unwrap(),
        before
    );
    assert_eq!(
        fs::read(fixture.layout.version_exe(&fixture.manifest.version)).unwrap(),
        b"owned new app\0\xff"
    );
    assert!(fixture.install().unwrap_err().contains("already"));
}

#[test]
fn competing_destination_and_denied_selection_preserve_published_and_foreign_data() {
    use lucis_rover_platform::fs::FileReference;
    let fixture = Fixture::new();
    let destination = fixture.layout.version_dir(&fixture.manifest.version);
    let error = install_using(
        &fixture.layout,
        &fixture.manifest,
        &Base::Folder(fixture.source.clone()),
        &fixture.public_key,
        &|label| {
            if label.starts_with("Installing") {
                fs::create_dir(&destination).unwrap();
                fs::write(destination.join("foreign"), b"competing directory").unwrap();
            }
            Ok(())
        },
        |_| panic!("a failed publication must not start backup"),
    )
    .unwrap_err();
    assert!(error.contains("already exists"));
    assert_eq!(
        fs::read(destination.join("foreign")).unwrap(),
        b"competing directory"
    );
    fs::remove_file(destination.join("foreign")).unwrap();
    fs::remove_dir(&destination).unwrap();
    let state_path = fixture.layout.root.join("versions.json");
    let before = fs::read(&state_path).unwrap();
    let reader = FileReference::open_snapshot(&state_path).unwrap();
    let error = fixture.install().unwrap_err();
    assert!(error.contains("published") && error.contains("selection could not be confirmed"));
    assert_eq!(fs::read(&state_path).unwrap(), before);
    assert_eq!(
        fs::read(destination.join(APP_EXE)).unwrap(),
        b"owned new app\0\xff"
    );
    drop(reader);
}

#[test]
fn local_manifests_and_packages_preserve_literal_parents_and_bound_input() {
    let fixture = Fixture::new();
    let source = fixture.root.join("feed. ");
    let alias = fixture.root.join("feed");
    fs::create_dir(os_path(&source)).unwrap();
    fs::create_dir(&alias).unwrap();
    for name in [MANIFEST, "package.zip"] {
        fs::copy(fixture.source.join(name), os_path(&source.join(name))).unwrap();
    }
    let alias_manifest = br#"{"version":"9.9.9","url":"different.zip"}"#;
    fs::write(alias.join(MANIFEST), alias_manifest).unwrap();
    fs::write(alias.join("package.zip"), b"wrong display alias").unwrap();
    let (manifest, base) = fetch_manifest(&Source::Folder(source)).unwrap();
    assert_eq!(manifest.version, fixture.manifest.version);
    install_using(
        &fixture.layout,
        &manifest,
        &base,
        &fixture.public_key,
        &|_| Ok(()),
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(
        fs::read(fixture.layout.version_exe(&manifest.version)).unwrap(),
        b"owned new app\0\xff"
    );
    assert_eq!(fs::read(alias.join(MANIFEST)).unwrap(), alias_manifest);
    assert_eq!(
        fs::read(alias.join("package.zip")).unwrap(),
        b"wrong display alias"
    );
    assert!(
        read_local(&fixture.source.join("package.zip"), 8)
            .unwrap_err()
            .contains("limit")
    );
    let oversized = fixture.source.join(MANIFEST);
    let file = fs::File::create(&oversized).unwrap();
    file.set_len(MANIFEST_LIMIT as u64 + 1).unwrap();
    drop(file);
    assert!(
        fetch_manifest(&Source::Folder(fixture.source.clone()))
            .unwrap_err()
            .contains("limit")
    );
}
