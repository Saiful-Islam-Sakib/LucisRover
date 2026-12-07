//! Existing-file saves guarded by the loaded content and metadata.

use super::tasks::CancelToken;
use lucis_rover_ops::{
    osfs,
    textdiff::{self, Text},
};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Source {
    pub size: u64,
    pub modified: Option<SystemTime>,
    pub hash: Option<[u8; 32]>,
}

pub(crate) struct Request {
    pub path: PathBuf,
    pub source: Source,
    pub text: Arc<Text>,
}

#[derive(Debug)]
pub(crate) enum Outcome {
    Saved {
        source: Source,
        message: String,
    },
    Failed {
        message: String,
        may_have_changed: bool,
    },
}

impl Outcome {
    pub fn message(&self) -> &str {
        match self {
            Self::Saved { message, .. } | Self::Failed { message, .. } => message,
        }
    }

    pub fn may_have_changed(&self) -> bool {
        match self {
            Self::Saved { .. } => true,
            Self::Failed {
                may_have_changed, ..
            } => *may_have_changed,
        }
    }
}

pub(crate) fn save(request: &Request, cancel: &CancelToken, started: &AtomicBool) -> Outcome {
    save_with(request, cancel, started, write_existing)
}

fn write_existing(file: &mut File, bytes: &[u8]) -> io::Result<()> {
    file.seek(SeekFrom::Start(0))?;
    file.write_all(bytes)?;
    file.set_len(bytes.len() as u64)?;
    file.flush()
}

fn save_with(
    request: &Request,
    cancel: &CancelToken,
    started: &AtomicBool,
    write: impl FnOnce(&mut File, &[u8]) -> io::Result<()>,
) -> Outcome {
    let name = request
        .path
        .file_name()
        .unwrap_or(request.path.as_os_str())
        .to_string_lossy();
    let refused = |message| Outcome::Failed {
        message,
        may_have_changed: false,
    };
    let cancelled = || {
        refused(format!(
            "Save cancelled for {name} before writing; your unsaved comparison remains available."
        ))
    };
    if cancel.is_cancelled() {
        return cancelled();
    }
    if request.text.lossy {
        return refused(format!(
            "{name} contains unsupported characters and is read-only."
        ));
    }
    if request.source.modified.is_none() || request.source.hash.is_none() {
        return refused(format!(
            "Couldn't verify the original content or modification time of {name}. Reload it before saving."
        ));
    }
    let mut file = match osfs::open_for_update(&request.path) {
        Ok(file) => file,
        Err(error) => return refused(format!("Couldn't save {name}: {error}")),
    };
    match unchanged(&mut file, request.source) {
        Ok(true) => {}
        Ok(false) => {
            return refused(format!(
                "{name} was changed by another program after it was opened. Reload it before saving."
            ));
        }
        Err(error) => return refused(format!("Couldn't verify {name} before saving: {error}")),
    }
    if cancel.is_cancelled() {
        return cancelled();
    }
    let bytes = textdiff::encode(&request.text);
    let hash = Sha256::digest(&bytes).into();
    if cancel.is_cancelled() {
        return cancelled();
    }
    // Once mutation starts, finish it rather than cancelling a partly written file.
    started.store(true, Ordering::Release);
    if let Err(error) = write(&mut file, &bytes) {
        return Outcome::Failed {
            message: format!(
                "Couldn't save {name}: {error}. The file may be partly written; your unsaved comparison remains available."
            ),
            may_have_changed: true,
        };
    }
    drop(file);
    let (modified, message) = match osfs::metadata(&request.path)
        .and_then(|metadata| metadata.modified())
    {
        Ok(modified) => (Some(modified), format!("Saved {name}")),
        Err(error) => (
            None,
            format!(
                "Saved {name}, but couldn't read its updated modification time: {error}. Reload it before saving again."
            ),
        ),
    };
    Outcome::Saved {
        source: Source {
            size: bytes.len() as u64,
            modified,
            hash: Some(hash),
        },
        message,
    }
}

fn unchanged(file: &mut File, source: Source) -> io::Result<bool> {
    let metadata = file.metadata()?;
    if metadata.len() != source.size || Some(metadata.modified()?) != source.modified {
        return Ok(false);
    }
    let bytes = osfs::read_bounded(file, source.size)?;
    Ok(bytes.len() as u64 == source.size
        && Some(<[u8; 32]>::from(Sha256::digest(&bytes))) == source.hash)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::tests::Temp;
    use std::fs;

    fn request() -> (Temp, Request) {
        let temp = Temp::new("protected-save");
        let path = temp.0.join("edited.rs");
        fs::write(&path, b"original\n").unwrap();
        let metadata = fs::metadata(&path).unwrap();
        let request = Request {
            path,
            source: Source {
                size: metadata.len(),
                modified: Some(metadata.modified().unwrap()),
                hash: Some(Sha256::digest(b"original\n").into()),
            },
            text: Arc::new(textdiff::decode(b"changed\n")),
        };
        (temp, request)
    }

    #[test]
    fn cancellation_before_mutation_keeps_original_bytes() {
        let (_temp, request) = request();
        let cancel = CancelToken::default();
        cancel.cancel();
        let started = AtomicBool::new(false);
        let result = save(&request, &cancel, &started);
        assert!(matches!(
            result,
            Outcome::Failed {
                may_have_changed: false,
                ..
            }
        ));
        assert!(result.message().contains("cancelled"));
        assert!(!started.load(Ordering::Acquire));
        assert_eq!(fs::read(&request.path).unwrap(), b"original\n");
    }

    #[test]
    fn cancellation_during_mutation_finishes_the_started_write() {
        let (_temp, request) = request();
        let cancel = CancelToken::default();
        let started = AtomicBool::new(false);
        let result = save_with(&request, &cancel, &started, |file, bytes| {
            assert!(started.load(Ordering::Acquire));
            cancel.cancel();
            write_existing(file, bytes)
        });
        assert!(matches!(result, Outcome::Saved { .. }));
        assert_eq!(fs::read(&request.path).unwrap(), b"changed\n");
    }

    #[test]
    fn failed_partial_writes_report_the_effect_and_retain_original_version() {
        let (_temp, request) = request();
        let started = AtomicBool::new(false);
        let result = save_with(
            &request,
            &CancelToken::default(),
            &started,
            |file, bytes| {
                file.seek(SeekFrom::Start(0))?;
                file.write_all(&bytes[..2])?;
                Err(io::Error::other("controlled partial write"))
            },
        );
        assert!(matches!(
            result,
            Outcome::Failed {
                may_have_changed: true,
                ..
            }
        ));
        assert!(result.message().contains("partly written"));
        assert!(started.load(Ordering::Acquire));
        assert_eq!(fs::read(&request.path).unwrap(), b"chiginal\n");
    }
}
