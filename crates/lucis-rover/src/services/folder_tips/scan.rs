use crate::services::tasks::CancelToken;
use lucis_rover_core::format::format_size;
use lucis_rover_ops::osfs;
use std::{
    path::Path,
    time::{Duration, Instant},
};

const MAX_ITEMS: usize = 50_000;
const MAX_TIME: Duration = Duration::from_millis(1500);
const NAMES_SHOWN: usize = 4;

pub(super) fn summarize(root: &Path, cancel: &CancelToken) -> Result<String, String> {
    summarize_limited(root, cancel, MAX_ITEMS, MAX_TIME)
}

pub(super) fn summarize_limited(
    root: &Path,
    cancel: &CancelToken,
    max_items: usize,
    max_time: Duration,
) -> Result<String, String> {
    let start = Instant::now();
    let mut folders = Vec::new();
    let mut files = Vec::new();
    let mut bytes = 0u64;
    let mut count = 0usize;
    let mut incomplete = None;
    let mut stack = vec![root.to_path_buf()];
    let mut top = true;
    'walk: while let Some(dir) = stack.pop() {
        checkpoint(cancel)?;
        if start.elapsed() >= max_time {
            incomplete.get_or_insert_with(|| "The folder-tip time limit was reached.".into());
            break;
        }
        let entries = match osfs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) => {
                let message = format!("Couldn't read {}: {error}", dir.display());
                if top {
                    return Err(message);
                }
                incomplete.get_or_insert(message);
                continue;
            }
        };
        for entry in entries {
            checkpoint(cancel)?;
            if count == max_items || start.elapsed() >= max_time {
                incomplete.get_or_insert_with(|| "The folder-tip scan limit was reached.".into());
                break 'walk;
            }
            count += 1;
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    incomplete
                        .get_or_insert_with(|| format!("Couldn't read a folder entry: {error}"));
                    continue;
                }
            };
            let kind = match entry.file_type() {
                Ok(kind) => kind,
                Err(error) => {
                    incomplete.get_or_insert_with(|| {
                        format!("Couldn't inspect {}: {error}", entry.path().display())
                    });
                    continue;
                }
            };
            if top {
                let name = entry.file_name().to_string_lossy().into_owned();
                if kind.is_dir() {
                    folders.push(name);
                } else {
                    files.push(name);
                }
            }
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file() {
                checkpoint(cancel)?;
                match entry.metadata() {
                    Ok(metadata) => match bytes.checked_add(metadata.len()) {
                        Some(total) => bytes = total,
                        None => {
                            bytes = u64::MAX;
                            incomplete.get_or_insert_with(|| {
                                "The folder size exceeds the numeric limit.".into()
                            });
                        }
                    },
                    Err(error) => {
                        incomplete.get_or_insert_with(|| {
                            format!("Couldn't inspect {}: {error}", entry.path().display())
                        });
                    }
                }
            }
        }
        top = false;
    }
    if folders.is_empty() && files.is_empty() && incomplete.is_none() {
        return Ok("Empty folder".to_owned());
    }
    let mut lines = vec![format!(
        "Size: {}{}",
        if incomplete.is_some() {
            "at least "
        } else {
            ""
        },
        format_size(bytes)
    )];
    for (label, names) in [("Folders", &mut folders), ("Files", &mut files)] {
        if names.is_empty() {
            continue;
        }
        names.sort_by_key(|name| name.to_lowercase());
        let mut shown = names[..names.len().min(NAMES_SHOWN)].join(", ");
        if names.len() > NAMES_SHOWN {
            shown.push_str(", \u{2026}");
        }
        lines.push(format!("{label}: {shown}"));
    }
    if let Some(error) = incomplete {
        lines.push(format!("Incomplete: {error}"));
    }
    Ok(lines.join("\n"))
}

fn checkpoint(cancel: &CancelToken) -> Result<(), String> {
    if cancel.is_cancelled() {
        Err("Folder tip cancelled.".into())
    } else {
        Ok(())
    }
}
