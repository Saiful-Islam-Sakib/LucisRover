//! Release signing for Lucis Rover updates.
//!
//! ```text
//! lucis-rover-release keygen <private-key-file> <public-key-file>
//! lucis-rover-release certify <root-key-file> <release-public-key-file> <number> <cert.json>
//! lucis-rover-release check-key <private-key-file> <root-public-key-file> [--cert <cert.json>]
//! lucis-rover-release sign <private-key-file> <version> <package.zip> <update.json> [notes-file] [--cert <cert.json>]
//! ```
//!
//! Two-level keys: the **root** key's public half is built into the app
//! (`crates\lucis-rover\update-key.pub`); the root private key stays offline and is only used by
//! `certify`, which vouches for a numbered **release** key. `sign` signs a package with the
//! release key and copies its certificate into `update.json`, which is published next to the
//! package. Keep private keys secret and out of the repository.

#![forbid(unsafe_code)]

use std::{fs, path::Path, process::ExitCode};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut cert = None;
    if let Some(i) = args.iter().position(|a| a == "--cert")
        && i + 1 < args.len()
    {
        cert = Some(args.remove(i + 1));
        args.remove(i);
    }
    let cert = cert.as_deref();
    let r = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["keygen", private, public] => keygen(Path::new(private), Path::new(public)),
        ["certify", root, public, serial, out] => certify(root, public, serial, out),
        ["check-key", key, root] => check_key_file(key, root, cert),
        ["sign", key, version, zip, out] => sign(key, version, zip, out, None, cert),
        ["sign", key, version, zip, out, notes] => sign(key, version, zip, out, Some(notes), cert),
        _ => Err("usage:\n  lucis-rover-release keygen <private-key-file> <public-key-file>\n  \
                  lucis-rover-release certify <root-key-file> <release-public-key-file> <number> <cert.json>\n  \
                  lucis-rover-release check-key <private-key-file> <root-public-key-file> [--cert <cert.json>]\n  \
                  lucis-rover-release sign <private-key-file> <version> <package.zip> <update.json> [notes-file] [--cert <cert.json>]"
            .to_owned()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn keygen(private: &Path, public: &Path) -> Result<(), String> {
    if private.exists() {
        return Err(format!(
            "{} already exists; refusing to overwrite a key.",
            private.display()
        ));
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| format!("no random numbers: {e}"))?;
    let key = SigningKey::from_bytes(&seed);
    fs::write(private, hex(&seed)).map_err(|e| format!("{}: {e}", private.display()))?;
    fs::write(public, hex(key.verifying_key().as_bytes()))
        .map_err(|e| format!("{}: {e}", public.display()))?;
    println!(
        "Private key: {} (keep it secret and backed up)\nPublic key:  {}",
        private.display(),
        public.display()
    );
    Ok(())
}

fn read_key(path: &str) -> Result<SigningKey, String> {
    let seed: [u8; 32] = fs::read_to_string(path)
        .ok()
        .and_then(|s| unhex(&s))
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| format!("{path} isn't a private key made by keygen"))?;
    Ok(SigningKey::from_bytes(&seed))
}

fn read_cert(path: &str) -> Result<serde_json::Value, String> {
    let text = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("{path} isn't a release certificate: {e}"))
}

fn check_key_file(key: &str, root: &str, cert: Option<&str>) -> Result<(), String> {
    let key = read_key(key)?;
    let root = fs::read_to_string(root).map_err(|e| format!("{root}: {e}"))?;
    let cert = cert.map(read_cert).transpose()?;
    check_signing_key(&key, &root, cert.as_ref())?;
    println!("The signing key matches the app's trusted update key.");
    Ok(())
}

fn check_signing_key(
    key: &SigningKey,
    root: &str,
    cert: Option<&serde_json::Value>,
) -> Result<(), String> {
    let root_bytes: [u8; 32] = unhex(root)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("The app's root public key is invalid.")?;
    let root = VerifyingKey::from_bytes(&root_bytes).map_err(|e| e.to_string())?;
    let Some(cert) = cert else {
        return if key.verifying_key() == root {
            Ok(())
        } else {
            Err("Without a certificate, the signing key must match the app's root key.".into())
        };
    };
    let serial = cert["serial"]
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0)
        .ok_or("The release certificate has an invalid serial.")?;
    let public = cert["key"]
        .as_str()
        .ok_or("The certificate has no public key.")?;
    if public != hex(key.verifying_key().as_bytes()) {
        return Err("The signing key does not match the certified release key.".into());
    }
    let signature: [u8; 64] = cert["signature"]
        .as_str()
        .and_then(unhex)
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or("The release certificate has an invalid signature.")?;
    root.verify_strict(
        lucis_rover_launcher::release_key_message(serial, public).as_bytes(),
        &Signature::from_bytes(&signature),
    )
    .map_err(|_| "The release certificate is not signed by the app's root key.".into())
}

fn certify(root: &str, public: &str, serial: &str, out: &str) -> Result<(), String> {
    let root = read_key(root)?;
    let key = fs::read_to_string(public)
        .map_err(|e| format!("{public}: {e}"))?
        .trim()
        .to_ascii_lowercase();
    if unhex(&key).is_none_or(|k| k.len() != 32) {
        return Err(format!("{public} isn't a public key made by keygen"));
    }
    let serial: u32 = serial
        .parse()
        .ok()
        .filter(|&n| n > 0)
        .ok_or("the key number must be 1 or more")?;
    let signature = root.sign(lucis_rover_launcher::release_key_message(serial, &key).as_bytes());
    let cert = serde_json::json!({
        "serial": serial,
        "key": key,
        "signature": hex(&signature.to_bytes()),
    });
    fs::write(out, serde_json::to_string_pretty(&cert).unwrap())
        .map_err(|e| format!("{out}: {e}"))?;
    println!("Certified release key #{serial} -> {out}");
    Ok(())
}

fn sign(
    key: &str,
    version: &str,
    zip: &str,
    out: &str,
    notes: Option<&str>,
    cert: Option<&str>,
) -> Result<(), String> {
    if !lucis_rover_launcher::valid_version(version) {
        return Err("The release version is invalid.".into());
    }
    let key = read_key(key)?;
    let cert: Option<serde_json::Value> = match cert {
        Some(c) => {
            let v = read_cert(c)?;
            // Catches signing with a stale or wrong key (e.g. an old CI secret).
            if v["key"].as_str() != Some(hex(key.verifying_key().as_bytes()).as_str()) {
                return Err(format!(
                    "The signing key isn't the release key certified in {c}."
                ));
            }
            Some(v)
        }
        None => None,
    };
    let bytes = fs::read(zip).map_err(|e| format!("{zip}: {e}"))?;
    let sha = hex(&Sha256::digest(&bytes));
    let signature = key.sign(lucis_rover_launcher::update_message(version, &sha).as_bytes());
    let notes = match notes {
        Some(n) => fs::read_to_string(n).map_err(|e| format!("{n}: {e}"))?,
        None => String::new(),
    };
    let name = Path::new(zip)
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("bad package name")?;
    let mut manifest = serde_json::json!({
        "version": version,
        "notes": notes.trim(),
        "url": name,
        "sha256": sha,
        "signature": hex(&signature.to_bytes()),
    });
    if let Some(c) = cert {
        manifest["release_key"] = c;
    }
    fs::write(out, serde_json::to_string_pretty(&manifest).unwrap())
        .map_err(|e| format!("{out}: {e}"))?;
    println!("Signed {name} ({version}) -> {out}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn certificate(root: &SigningKey, release: &SigningKey) -> serde_json::Value {
        let public = hex(release.verifying_key().as_bytes());
        let signature = root.sign(lucis_rover_launcher::release_key_message(1, &public).as_bytes());
        serde_json::json!({"serial": 1, "key": public, "signature": hex(&signature.to_bytes())})
    }

    #[test]
    fn release_preflight_rejects_stale_keys_and_untrusted_certificates() {
        let root = SigningKey::from_bytes(&[1; 32]);
        let release = SigningKey::from_bytes(&[2; 32]);
        let other = SigningKey::from_bytes(&[3; 32]);
        let public = hex(root.verifying_key().as_bytes());
        let cert = certificate(&root, &release);
        assert!(check_signing_key(&release, &public, Some(&cert)).is_ok());
        assert!(check_signing_key(&other, &public, Some(&cert)).is_err());
        assert!(
            check_signing_key(&release, &public, Some(&certificate(&other, &release))).is_err()
        );
        let mut bad = cert;
        bad["serial"] = serde_json::json!(0);
        assert!(check_signing_key(&release, &public, Some(&bad)).is_err());
    }

    #[test]
    fn uncertified_signing_requires_the_original_root_key() {
        let root = SigningKey::from_bytes(&[1; 32]);
        let release = SigningKey::from_bytes(&[2; 32]);
        let public = hex(root.verifying_key().as_bytes());
        assert!(check_signing_key(&root, &public, None).is_ok());
        assert!(check_signing_key(&release, &public, None).is_err());
        assert!(check_signing_key(&root, "invalid", None).is_err());
    }
}
