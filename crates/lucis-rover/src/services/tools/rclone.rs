use std::{
    io::{Cursor, Read, Write},
    path::Path,
};

use pgp::{
    composed::{CleartextSignedMessage, Deserializable, SignedPublicKey},
    types::KeyDetails,
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use zip::ZipArchive;

const RELEASE_API: &str = "https://api.github.com/repos/rclone/rclone/releases/latest";
const RELEASES: &str = "https://github.com/rclone/rclone/releases/download";
const FINGERPRINT: &str = "FBF737ECE9F8AB18604BD2AC93935E02FF3B54FA";
const MAX_METADATA: usize = 2 * 1024 * 1024;
const MAX_MANIFEST: usize = 1024 * 1024;
const MAX_ARCHIVE: usize = 100 * 1024 * 1024;
const MAX_EXECUTABLE: u64 = 100 * 1024 * 1024;
const MAX_LICENSE: u64 = 256 * 1024;
const MAX_ARCHIVE_ENTRIES: usize = 4096;
const DOWNLOAD_SECS: u64 = 300;

const SIGNING_KEY: &str = include_str!("../rclone-signing-key.asc");

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    browser_download_url: String,
}

pub(super) fn install_latest() -> Result<(), String> {
    let architecture = windows_architecture()?;
    let release_bytes = crate::services::update::delivery::download(RELEASE_API, 30, MAX_METADATA)
        .map_err(|error| format!("Couldn't inspect the latest rclone release: {error}"))?;
    let release: Release = serde_json::from_slice(&release_bytes)
        .map_err(|error| format!("Couldn't parse the rclone release response: {error}"))?;
    if release.draft || release.prerelease || !valid_stable_tag(&release.tag_name) {
        return Err("The latest rclone release is not a supported stable version.".into());
    }

    let asset_name = format!("rclone-{}-windows-{architecture}.zip", release.tag_name);
    let asset_url = format!("{RELEASES}/{}/{asset_name}", release.tag_name);
    let matching: Vec<_> = release
        .assets
        .iter()
        .filter(|asset| asset.name == asset_name)
        .collect();
    let [asset] = matching.as_slice() else {
        return Err(format!(
            "The stable rclone release doesn't contain exactly one {asset_name} asset."
        ));
    };
    if asset.size == 0 || asset.size > MAX_ARCHIVE as u64 {
        return Err("The rclone archive has an invalid or unsupported size.".into());
    }
    if asset.browser_download_url != asset_url {
        return Err("The rclone release asset URL did not match the official release path.".into());
    }

    let manifest_url = format!("{RELEASES}/{}/SHA256SUMS", release.tag_name);
    let manifest = crate::services::update::delivery::download(&manifest_url, 30, MAX_MANIFEST)
        .map_err(|error| {
            format!("Couldn't retrieve the signed rclone checksum manifest: {error}")
        })?;
    let signed_text = verify_manifest(&manifest)?;
    let expected_hash = checksum_for(&signed_text, &asset_name)?;

    let archive =
        crate::services::update::delivery::download(&asset_url, DOWNLOAD_SECS, MAX_ARCHIVE)
            .map_err(|error| format!("Couldn't download the rclone archive: {error}"))?;
    if archive.len() as u64 != asset.size {
        return Err(format!(
            "The downloaded rclone archive size changed (expected {}, received {}).",
            asset.size,
            archive.len()
        ));
    }
    let actual_hash = hex(&Sha256::digest(&archive));
    if !actual_hash.eq_ignore_ascii_case(&expected_hash) {
        return Err("The downloaded rclone archive failed its signed SHA-256 check.".into());
    }

    let folder = format!("rclone-{}-windows-{architecture}", release.tag_name);
    let (executable, license) = extract_payload(&archive, &folder)?;
    publish_payload(&executable, &license)
}

fn windows_architecture() -> Result<&'static str, String> {
    match std::env::consts::ARCH {
        "x86_64" => Ok("amd64"),
        "aarch64" => Ok("arm64"),
        "x86" => Ok("386"),
        architecture => Err(format!(
            "On-demand rclone installation doesn't support Windows architecture {architecture}."
        )),
    }
}

fn valid_stable_tag(tag: &str) -> bool {
    tag.strip_prefix('v').is_some_and(|version| {
        let mut parts = version.split('.');
        let parts: Vec<_> = parts.by_ref().collect();
        parts.len() >= 3
            && parts
                .iter()
                .all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    })
}

fn verify_manifest(bytes: &[u8]) -> Result<String, String> {
    let key = SignedPublicKey::from_armor_single(Cursor::new(SIGNING_KEY.as_bytes()))
        .map_err(|error| format!("The embedded rclone signing key couldn't be parsed: {error}"))?
        .0;
    let fingerprint = format!("{:X}", key.primary_key.fingerprint());
    if fingerprint != FINGERPRINT {
        return Err(format!(
            "The embedded rclone signing key fingerprint is unexpected: {fingerprint}."
        ));
    }
    let signed = CleartextSignedMessage::from_armor(Cursor::new(bytes))
        .map_err(|error| {
            format!("The rclone checksum manifest isn't a valid PGP signature: {error}")
        })?
        .0;
    signed
        .verify(&key.primary_key)
        .map_err(|error| format!("The rclone checksum signature is invalid: {error}"))?;
    Ok(signed.signed_text())
}

fn checksum_for(manifest: &str, asset_name: &str) -> Result<String, String> {
    let mut found = None;
    for line in manifest.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() == 2 && fields[1] == asset_name {
            if found.is_some() {
                return Err(
                    "The signed rclone manifest contains duplicate archive checksums.".into(),
                );
            }
            if fields[0].len() != 64 || !fields[0].bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err("The signed rclone archive checksum is malformed.".into());
            }
            found = Some(fields[0].to_owned());
        }
    }
    found.ok_or_else(|| "The signed rclone manifest doesn't list the selected archive.".into())
}

fn extract_payload(archive: &[u8], folder: &str) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut zip = ZipArchive::new(Cursor::new(archive))
        .map_err(|error| format!("The signed rclone archive is not a valid ZIP: {error}"))?;
    if zip.len() > MAX_ARCHIVE_ENTRIES {
        return Err("The rclone archive contains too many entries.".into());
    }
    let executable = read_member(&mut zip, &format!("{folder}/rclone.exe"), MAX_EXECUTABLE)?;
    if executable.is_empty() {
        return Err("The rclone archive contains an empty executable.".into());
    }
    let license = read_member(&mut zip, &format!("{folder}/COPYING"), MAX_LICENSE)?;
    if license.is_empty() {
        return Err("The rclone archive contains an empty license notice.".into());
    }
    Ok((executable, license))
}

fn read_member(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    expected: &str,
    limit: u64,
) -> Result<Vec<u8>, String> {
    let mut found = None;
    for index in 0..zip.len() {
        let entry = zip
            .by_index(index)
            .map_err(|error| format!("Couldn't inspect the rclone archive: {error}"))?;
        if entry.name() != expected {
            continue;
        }
        if found.is_some() || entry.is_dir() {
            return Err(format!(
                "The rclone archive contains an ambiguous {expected} entry."
            ));
        }
        if entry.size() > limit {
            return Err(format!(
                "The rclone archive's {expected} entry is too large."
            ));
        }
        let mut contents = Vec::with_capacity(entry.size() as usize);
        entry
            .take(limit + 1)
            .read_to_end(&mut contents)
            .map_err(|error| {
                format!("Couldn't read {expected} from the rclone archive: {error}")
            })?;
        if contents.len() as u64 > limit {
            return Err(format!(
                "The rclone archive's {expected} entry is too large."
            ));
        }
        found = Some(contents);
    }
    found.ok_or_else(|| format!("The rclone archive is missing {expected}."))
}

fn publish_payload(executable: &[u8], license: &[u8]) -> Result<(), String> {
    let directory = super::managed_tools_dir()
        .ok_or("No user-writable application data directory is available for rclone.")?;
    lucis_rover_platform::fs::osfs::create_dir_all(&directory)
        .map_err(|error| format!("Couldn't create the app-managed tools directory: {error}"))?;
    publish_payload_to(&directory, executable, license)
}

fn publish_payload_to(directory: &Path, executable: &[u8], license: &[u8]) -> Result<(), String> {
    let license_path = directory.join("rclone-COPYING.txt");
    match lucis_rover_platform::fs::osfs::read(&license_path) {
        Ok(existing) if existing == license => {}
        Ok(_) => {
            return Err(
                "An existing rclone license notice differs from the verified release; it was preserved."
                    .into(),
            );
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            write_new(&license_path, license)?;
        }
        Err(error) => {
            return Err(format!(
                "Couldn't inspect the existing rclone license notice: {error}"
            ));
        }
    }
    let executable_path = directory.join("rclone.exe");
    write_new(&executable_path, executable)?;
    Ok(())
}

fn write_new(path: &Path, contents: &[u8]) -> Result<(), String> {
    let mut created =
        lucis_rover_platform::fs::CreatedEntry::create_file(path).map_err(|error| {
            format!(
                "Couldn't create {} without replacing existing data: {error}",
                path.display()
            )
        })?;
    let result = created
        .file_mut()
        .write_all(contents)
        .and_then(|()| created.file_mut().sync_all());
    match result {
        Ok(()) => Ok(()),
        Err(error) => {
            let cleanup = created
                .discard()
                .err()
                .map(|cleanup| format!(" Exact partial-file cleanup also failed: {cleanup}"))
                .unwrap_or_default();
            Err(format!(
                "Couldn't finish writing {}: {error}.{cleanup}",
                path.display()
            ))
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const SIGNED_FIXTURE: &[u8] = include_bytes!("testdata/rclone-SHA256SUMS-v1.76.1.asc");

    #[test]
    fn stable_tags_reject_paths_and_prereleases() {
        assert!(valid_stable_tag("v1.76.1"));
        assert!(!valid_stable_tag("v1.76"));
        assert!(!valid_stable_tag("v1.76.1-rc1"));
        assert!(!valid_stable_tag("v1.76.1/../../other"));
    }

    #[test]
    fn embedded_key_matches_the_pinned_release_fingerprint() {
        let key = SignedPublicKey::from_armor_single(Cursor::new(SIGNING_KEY.as_bytes()))
            .unwrap()
            .0;
        assert_eq!(format!("{:X}", key.primary_key.fingerprint()), FINGERPRINT);
    }

    #[test]
    fn official_release_signature_verifies_and_tampered_manifest_is_rejected() {
        let text = verify_manifest(SIGNED_FIXTURE).unwrap();
        assert_eq!(
            checksum_for(&text, "rclone-v1.76.1-windows-amd64.zip").unwrap(),
            "dd427474e0cdb8bf1461c742340c893f153ec7bede92e5c1c80659248ec1dfa8"
        );
        let changed = String::from_utf8(SIGNED_FIXTURE.to_vec())
            .unwrap()
            .replace("dd427474", "ed427474");
        assert!(verify_manifest(changed.as_bytes()).is_err());
    }

    #[test]
    fn signed_manifest_checksums_require_one_well_formed_exact_asset() {
        let name = "rclone-v1.76.1-windows-amd64.zip";
        assert_eq!(
            checksum_for(&format!("{}  {name}\n", "a".repeat(64)), name).unwrap(),
            "a".repeat(64)
        );
        assert!(checksum_for("bad  rclone-v1.76.1-windows-amd64.zip\n", name).is_err());
        assert!(checksum_for("", name).is_err());
        assert!(
            checksum_for(
                &format!("{}  {name}\n{}  {name}\n", "a".repeat(64), "b".repeat(64)),
                name
            )
            .is_err()
        );
    }

    #[test]
    fn archive_extraction_selects_only_expected_bounded_files() {
        let folder = "rclone-v1.76.1-windows-amd64";
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut bytes);
            zip.start_file(
                format!("{folder}/rclone.exe"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(b"owned executable").unwrap();
            zip.start_file(
                format!("{folder}/COPYING"),
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
            zip.write_all(b"license notice").unwrap();
            zip.start_file("../rclone.exe", zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"untrusted alias").unwrap();
            zip.finish().unwrap();
        }
        assert_eq!(
            extract_payload(bytes.get_ref(), folder).unwrap(),
            (b"owned executable".to_vec(), b"license notice".to_vec())
        );
        assert!(extract_payload(b"not a zip", folder).is_err());
    }

    #[test]
    fn app_managed_publication_preserves_existing_executables() {
        let directory = std::env::temp_dir().join(format!(
            "lucis-rclone-install-{:032x}",
            windows::core::GUID::new().unwrap().to_u128()
        ));
        fs::create_dir(&directory).unwrap();
        let result = publish_payload_to(&directory, b"verified executable", b"verified license");
        assert!(result.is_ok(), "{result:?}");
        let executable_path = directory.join("rclone.exe");
        let license_path = directory.join("rclone-COPYING.txt");
        assert_eq!(
            lucis_rover_platform::fs::osfs::read(&executable_path).unwrap(),
            b"verified executable"
        );
        assert_eq!(
            lucis_rover_platform::fs::osfs::read(&license_path).unwrap(),
            b"verified license"
        );
        let error =
            publish_payload_to(&directory, b"replacement", b"verified license").unwrap_err();
        assert!(error.contains("without replacing"));
        assert_eq!(
            lucis_rover_platform::fs::osfs::read(&executable_path).unwrap(),
            b"verified executable"
        );
        lucis_rover_platform::fs::osfs::remove_file(&executable_path).unwrap();
        lucis_rover_platform::fs::osfs::remove_file(&license_path).unwrap();
        fs::remove_dir(&directory).unwrap();
    }
}
