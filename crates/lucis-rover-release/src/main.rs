//! Release signing for Lucis Rover updates.
//!
//! ```text
//! lucis-rover-release keygen <private-key-file> <public-key-file>
//! lucis-rover-release certify <root-key-file> <release-public-key-file> <number> <cert.json>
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

use ed25519_dalek::{Signer, SigningKey};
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
        ["sign", key, version, zip, out] => sign(key, version, zip, out, None, cert),
        ["sign", key, version, zip, out, notes] => sign(key, version, zip, out, Some(notes), cert),
        _ => Err("usage:\n  lucis-rover-release keygen <private-key-file> <public-key-file>\n  \
                  lucis-rover-release certify <root-key-file> <release-public-key-file> <number> <cert.json>\n  \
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
    let key = read_key(key)?;
    let cert: Option<serde_json::Value> = match cert {
        Some(c) => {
            let v: serde_json::Value = fs::read_to_string(c)
                .ok()
                .and_then(|s| serde_json::from_str(&s).ok())
                .ok_or_else(|| format!("{c} isn't a certificate made by certify"))?;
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
