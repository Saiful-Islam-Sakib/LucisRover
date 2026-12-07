use super::Completion;
use crate::services::tasks::CancelToken;
use lucis_rover_ops::osfs;
use std::{io, path::Path};

const MAX_ENTRIES: usize = 20_000;
const MAX_MATCHES: usize = 30;

pub(super) fn complete(
    path: &Path,
    trailing_separator: bool,
    cancel: &CancelToken,
) -> Result<Completion, String> {
    checkpoint(cancel)?;
    let mut result = Completion::default();
    match osfs::metadata(path) {
        Ok(metadata) if metadata.is_dir() => result.exact = Some(path.to_path_buf()),
        Ok(_) => {}
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) => {}
        Err(error) => note(&mut result, || {
            format!("Couldn't inspect {}: {error}", path.display())
        }),
    }
    let (dir, prefix) = match path.parent() {
        Some(parent) if !trailing_separator => (
            parent,
            path.file_name()
                .map(|name| name.to_string_lossy().to_lowercase())
                .unwrap_or_default(),
        ),
        _ => (path, String::new()),
    };
    checkpoint(cancel)?;
    let entries = match osfs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            let message = format!(
                "Couldn't list folder completions in {}: {error}",
                dir.display()
            );
            if result.exact.is_none() {
                return Err(message);
            }
            note(&mut result, || message);
            return Ok(result);
        }
    };
    collect(&mut result, entries, &prefix, cancel)?;
    result.children.sort_by_cached_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    });
    result.children.truncate(MAX_MATCHES);
    Ok(result)
}

pub(super) fn collect(
    result: &mut Completion,
    entries: impl Iterator<Item = io::Result<osfs::DirEntry>>,
    prefix: &str,
    cancel: &CancelToken,
) -> Result<(), String> {
    for (index, entry) in entries.enumerate() {
        checkpoint(cancel)?;
        if index == MAX_ENTRIES {
            note(result, || {
                "Folder completion is limited to the first 20,000 entries.".into()
            });
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                note(result, || {
                    format!("Some folder completions couldn't be read: {error}")
                });
                continue;
            }
        };
        if !entry
            .file_name()
            .to_string_lossy()
            .to_lowercase()
            .starts_with(prefix)
        {
            continue;
        }
        checkpoint(cancel)?;
        let kind = match entry.file_type() {
            Ok(kind) => kind,
            Err(error) => {
                note(result, || {
                    format!("Couldn't inspect {}: {error}", entry.path().display())
                });
                continue;
            }
        };
        let is_dir = if kind.is_symlink() {
            match osfs::metadata(&entry.path()) {
                Ok(metadata) => metadata.is_dir(),
                Err(error) => {
                    note(result, || {
                        format!("Couldn't inspect {}: {error}", entry.path().display())
                    });
                    false
                }
            }
        } else {
            kind.is_dir()
        };
        if is_dir && Some(&entry.path()) != result.exact.as_ref() {
            result.children.push(entry.path());
        }
    }
    Ok(())
}

fn checkpoint(cancel: &CancelToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Folder completion cancelled.".into())
    } else {
        Ok(())
    }
}

fn note(result: &mut Completion, message: impl FnOnce() -> String) {
    result.warning.get_or_insert_with(message);
}
