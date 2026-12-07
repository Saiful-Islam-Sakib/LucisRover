use super::{Next, Visit, open, output::Outputs, safe_archive_name, stream, walk_file};
use lucis_rover_core::tasks::panic_message;
use lucis_rover_platform::fs::FileReference;
use std::{
    fs::File,
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

/// An extracted copy remains owned until an external application accepts it.
#[derive(Debug)]
pub(crate) struct ExtractedFile {
    path: PathBuf,
    entries: Vec<(PathBuf, FileReference)>,
}

impl ExtractedFile {
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn open_with(
        mut self,
        open: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let _pins = self
                .entries
                .iter()
                .map(|(path, reference)| reference.pin_path(path))
                .collect::<io::Result<Vec<_>>>()
                .map_err(|error| format!("Couldn't confirm the temporary archive copy: {error}"))?;
            open(self.path())
        }));
        match result {
            Ok(Ok(())) => {
                // Shell acceptance doesn't mean the external app has finished reading/editing.
                self.entries.clear();
                Ok(())
            }
            Ok(Err(error)) => Err(with_cleanup(error, self.cleanup())),
            Err(payload) => {
                self.entries.clear();
                Err(format!(
                    "Opening the archive copy failed: {}; the copy was retained at {} because launch effects are unknown.",
                    panic_message(payload),
                    self.path.display()
                ))
            }
        }
    }

    fn cleanup(&mut self) -> Vec<String> {
        std::mem::take(&mut self.entries)
            .into_iter()
            .rev()
            .filter_map(|(path, reference)| {
                reference.discard().err().map(|error| {
                    format!(
                        "Couldn't clean up temporary archive output {}: {error}",
                        path.display()
                    )
                })
            })
            .collect()
    }
}

impl Drop for ExtractedFile {
    fn drop(&mut self) {
        for error in self.cleanup() {
            eprintln!("{error}");
        }
    }
}

fn with_cleanup(error: String, cleanup: Vec<String>) -> String {
    if cleanup.is_empty() {
        error
    } else {
        format!("{error}\n{}", cleanup.join("\n"))
    }
}

fn temporary_outputs(parent: &Path) -> io::Result<(PathBuf, Outputs)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    for _ in 0..32 {
        let root = parent.join(format!(
            "LucisRover-archive-{}-{stamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match Outputs::directory(&root) {
            Ok(outputs) => return Ok((root, outputs)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "couldn't reserve a new temporary archive folder without replacing existing data",
    ))
}

/// Extracts into a new owned child of the existing temporary parent.
pub(crate) fn extract_one(
    archive: &Path,
    name: &str,
    parent: &Path,
    keep_going: &dyn Fn() -> bool,
) -> Result<ExtractedFile, String> {
    if safe_archive_name(name).as_deref() != Some(name) {
        return Err("The requested archive entry name isn't safe.".into());
    }
    if !keep_going() {
        return Err("Opening the archive copy was cancelled.".into());
    }
    extract_from_file(archive, open(archive)?, name, parent, keep_going)
}

fn extract_from_file(
    archive: &Path,
    input: File,
    name: &str,
    parent: &Path,
    keep_going: &dyn Fn() -> bool,
) -> Result<ExtractedFile, String> {
    let (root, mut outputs) = temporary_outputs(parent)
        .map_err(|error| format!("Couldn't prepare a temporary archive folder: {error}"))?;
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut extracted = Err(format!("{name} wasn't found in the archive."));
        walk_file(archive, input, &mut |visit| {
            if !keep_going() {
                extracted = Err("Opening the archive copy was cancelled.".into());
                return Next::Stop;
            }
            match visit {
                Visit::File(entry, reader) if entry.name == name => {
                    extracted = (|| {
                        let index = outputs.create_file(name)?;
                        if !stream::pump(reader, outputs.file_mut(index), keep_going, &mut |_| {})?
                        {
                            return Err(io::Error::new(
                                io::ErrorKind::Interrupted,
                                "opening the archive copy was cancelled",
                            ));
                        }
                        outputs.complete(index);
                        Ok(())
                    })()
                    .map_err(|error: io::Error| format!("Couldn't extract {name}: {error}"));
                    Next::Stop
                }
                Visit::Error(entry, reason) if entry == name => {
                    extracted = Err(format!("Couldn't extract {name}: {reason}"));
                    Next::Stop
                }
                _ => Next::Continue,
            }
        })?;
        extracted?;
        if !keep_going() {
            return Err("Opening the archive copy was cancelled.".into());
        }
        outputs
            .references()
            .map_err(|error| format!("Couldn't retain the temporary archive copy: {error}"))
    }))
    .unwrap_or_else(|payload| {
        Err(format!(
            "Archive extraction failed: {}",
            panic_message(payload)
        ))
    });
    match result {
        Ok(entries) => {
            let path = name.split('/').fold(root, |path, part| path.join(part));
            drop(outputs);
            Ok(ExtractedFile { path, entries })
        }
        Err(error) => Err(with_cleanup(error, outputs.rollback())),
    }
}

#[cfg(test)]
mod tests;
