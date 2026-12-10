use super::{
    MAX_PACKAGE_BYTES,
    artifacts::{
        Artifacts, Entry, MAX_ENTRIES, MAX_EXPANDED, MAX_FILE, MAX_RECEIPTS, Receipt, UseContract,
        invalid, relative, verify_tree,
    },
    cleanup::{Cleanup, clean_tree},
    lifecycle::{LIFECYCLE_DOCUMENT, LIFECYCLE_FILE},
    valid_version,
};
use lucis_rover_platform::fs::{CreatedEntry, os_path, read_bounded};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

struct Tree {
    root: CreatedEntry,
    entries: Vec<(PathBuf, CreatedEntry)>,
    directories: BTreeMap<PathBuf, usize>,
}

impl Tree {
    fn add(
        &mut self,
        path: &Path,
        directory: bool,
        artifacts: &mut Artifacts,
        receipt: usize,
    ) -> io::Result<usize> {
        if directory && let Some(&index) = self.directories.get(path) {
            return Ok(index);
        }
        let mut parent = None;
        let mut prefix = PathBuf::new();
        if let Some(path) = path.parent() {
            for component in path.components() {
                prefix.push(component);
                parent = Some(if let Some(&index) = self.directories.get(&prefix) {
                    index
                } else {
                    self.create(&prefix, parent, true, artifacts, receipt)?
                });
            }
        }
        self.create(path, parent, directory, artifacts, receipt)
    }

    fn create(
        &mut self,
        path: &Path,
        parent: Option<usize>,
        directory: bool,
        artifacts: &mut Artifacts,
        receipt: usize,
    ) -> io::Result<usize> {
        if self.entries.len() >= MAX_ENTRIES {
            return Err(invalid("The update exceeds its output-entry limit."));
        }
        let parent = parent.map_or(&self.root, |index| &self.entries[index].1);
        let name = path
            .file_name()
            .ok_or_else(|| invalid("The update entry has no filename."))?;
        let created = if directory {
            parent.create_directory_child(name)?
        } else {
            parent.create_file_child(name)?
        };
        let index = self.entries.len();
        self.entries.push((path.to_owned(), created));
        if directory {
            self.directories.insert(path.to_owned(), index);
        }
        let identity = self.entries[index].1.identity()?;
        artifacts.store.edit()?.receipts[receipt]
            .entries
            .push(Entry {
                path: path.to_owned(),
                identity,
                directory,
                digest: (!directory).then(|| blake3::hash(&[]).to_hex().to_string()),
            });
        artifacts.save()?;
        Ok(index)
    }

    fn rollback(self) -> Vec<String> {
        let mut errors = Vec::new();
        for (path, entry) in self.entries.into_iter().rev() {
            if let Err(error) = entry.discard() {
                errors.push(format!(
                    "Couldn't clean the actual created update entry {}: {error}",
                    path.display()
                ));
            }
        }
        if let Err(error) = self.root.discard() {
            errors.push(format!("The created staging directory was kept: {error}"));
        }
        errors
    }
}

struct Part {
    path: PathBuf,
    directory: bool,
    size: u64,
}

fn catalog(
    zip: &mut zip::ZipArchive<io::Cursor<&[u8]>>,
    required: &str,
) -> io::Result<(Vec<Part>, bool)> {
    if zip.len() > MAX_ENTRIES
        || !relative(Path::new(required))
        || Path::new(required).components().count() != 1
    {
        return Err(invalid(
            "The update package has too many entries or an invalid executable name.",
        ));
    }
    let mut parts = Vec::with_capacity(zip.len());
    let mut seen = HashSet::new();
    let mut total = 0u64;
    let mut lifecycle = false;
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|_| invalid("Update entry names must be valid UTF-8."))?;
        let name = name.strip_suffix('/').unwrap_or(name);
        let path = PathBuf::from(name);
        if !relative(&path)
            || name
                .split(['/', '\\'])
                .any(|name| matches!(name, "" | "." | ".."))
            || !seen.insert(path.clone())
            || entry
                .unix_mode()
                .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o040000 | 0o100000))
        {
            return Err(invalid(
                "The update contains an escaping, repeated or special-file entry.",
            ));
        }
        total = total
            .checked_add(entry.size())
            .ok_or_else(|| invalid("Update sizes overflowed."))?;
        if entry.size() > MAX_FILE || total > MAX_EXPANDED {
            return Err(invalid("The update exceeds its expanded-size limit."));
        }
        if path.as_os_str().eq_ignore_ascii_case(LIFECYCLE_FILE) {
            if path != Path::new(LIFECYCLE_FILE)
                || entry.is_dir()
                || read_bounded(&mut entry, LIFECYCLE_DOCUMENT.len() as u64)? != LIFECYCLE_DOCUMENT
            {
                return Err(invalid(
                    "The update requires an unsupported version-use lifecycle; use its installer.",
                ));
            }
            lifecycle = true;
        }
        parts.push(Part {
            path,
            directory: entry.is_dir(),
            size: entry.size(),
        });
    }
    if !parts
        .iter()
        .any(|part| !part.directory && part.path.as_os_str().eq_ignore_ascii_case(required))
    {
        return Err(invalid(format!("The update package has no {required}.")));
    }
    Ok((parts, lifecycle))
}

/// Publishes one verified package without replacing an existing version or adopting staging paths.
/// Signature/trust policy belongs to the caller.
pub fn publish_package(
    root: &Path,
    version: &str,
    package: &[u8],
    required: &str,
) -> io::Result<()> {
    publish_using(root, version, package, required, |_| {})
}

pub(super) fn publish_using(
    root: &Path,
    version: &str,
    package: &[u8],
    required: &str,
    before_publish: impl FnOnce(&Path),
) -> io::Result<()> {
    if !valid_version(version) || package.len() > MAX_PACKAGE_BYTES {
        return Err(invalid("The update version or package size is invalid."));
    }
    let mut artifacts = Artifacts::open(root)?;
    let destination = root.join("app").join(version);
    match fs::symlink_metadata(os_path(&destination)) {
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "The version destination already exists. Its contents were kept; use version switching for an installed version.",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if artifacts.store.value().receipts.len() >= MAX_RECEIPTS {
        return Err(invalid(
            "Too many retained update receipts; resolve their cleanup diagnostics first.",
        ));
    }
    let mut zip = zip::ZipArchive::new(io::Cursor::new(package))?;
    let (parts, lifecycle) = catalog(&mut zip, required)?;
    let random = lucis_rover_platform::random::bytes::<16>()?;
    let stage = format!(
        ".update-{}.partial",
        random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let stage_path = root.join("app").join(&stage);
    let created = CreatedEntry::create_directory(&stage_path)?;
    let mut tree = Tree {
        root: created,
        entries: Vec::new(),
        directories: BTreeMap::new(),
    };
    let index = artifacts.store.value().receipts.len();
    let mut published = false;
    let mut released = false;
    let result = (|| {
        artifacts.store.edit()?.receipts.push(Receipt {
            version: version.to_owned(),
            stage,
            directory: tree.root.identity()?,
            entries: Vec::new(),
            ready: false,
            published: false,
            usage: None,
            retiring: false,
        });
        artifacts.save()?;
        let mut buffer = vec![0u8; 64 * 1024];
        for (part_index, part) in parts.iter().enumerate() {
            let output = tree.add(&part.path, part.directory, &mut artifacts, index)?;
            if part.directory {
                continue;
            }
            let mut source = zip.by_index(part_index)?;
            let destination = tree.entries[output].1.file_mut();
            let mut hash = blake3::Hasher::new();
            let mut written = 0u64;
            loop {
                let count = source.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                written = written
                    .checked_add(count as u64)
                    .ok_or_else(|| invalid("Update extraction size overflowed."))?;
                if written > part.size || written > MAX_FILE {
                    return Err(invalid("An update entry exceeded its declared size."));
                }
                destination.write_all(&buffer[..count])?;
                hash.update(&buffer[..count]);
            }
            if written != part.size {
                return Err(invalid("An update entry ended before its declared size."));
            }
            destination.sync_all()?;
            artifacts.store.edit()?.receipts[index].entries[output].digest =
                Some(hash.finalize().to_hex().to_string());
            artifacts.save()?;
        }
        let usage = if lifecycle {
            let entries = &artifacts.store.value().receipts[index].entries;
            let resource = entries
                .iter()
                .find(|entry| entry.path == Path::new(LIFECYCLE_FILE))
                .ok_or_else(|| invalid("The lifecycle resource receipt is missing."))?;
            let application = entries
                .iter()
                .find(|entry| entry.path.as_os_str().eq_ignore_ascii_case(required))
                .ok_or_else(|| invalid("The application receipt is missing."))?
                .clone();
            Some(UseContract {
                resource: resource.identity,
                application,
            })
        } else {
            None
        };
        artifacts.store.edit()?.receipts[index].usage = usage;
        artifacts.store.edit()?.receipts[index].ready = true;
        artifacts.save()?;
        tree.entries.clear();
        tree.directories.clear();
        released = true;
        before_publish(&stage_path);
        tree.root
            .publish_with_retry(&destination, false, |delay| {
                std::thread::sleep(delay);
                Ok(())
            })
            .map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!("Couldn't publish the actual created update directory: {error}"),
                )
            })?;
        published = true;
        artifacts.store.edit()?.receipts[index].published = true;
        artifacts.save()
    })();
    if let Err(error) = result {
        if published {
            return Err(io::Error::other(format!(
                "The version folder was published, but its receipt acknowledgment failed: {error}. It was retained; version selection was not performed."
            )));
        }
        if released {
            drop(tree);
            let mut receipt = artifacts.store.value().receipts[index].clone();
            let mut cleanup = Cleanup::default();
            let acknowledged = match clean_tree(&stage_path, &mut receipt, &mut cleanup) {
                Ok(true) => artifacts.forget(index),
                Ok(false) => {
                    artifacts.store.edit()?.receipts[index] = receipt;
                    artifacts.save()
                }
                Err(error) => Err(error),
            };
            if let Err(error) = acknowledged {
                cleanup.note(format!("Couldn't acknowledge staging cleanup: {error}"));
            }
            return Err(io::Error::new(
                error.kind(),
                format!("{error}\n{}", cleanup.notes.join("\n")),
            ));
        }
        let mut errors = tree.rollback();
        if errors.is_empty()
            && artifacts.store.value().receipts.len() > index
            && let Err(error) = artifacts.forget(index)
        {
            errors.push(format!("Couldn't acknowledge staging cleanup: {error}"));
        }
        return Err(io::Error::new(
            error.kind(),
            format!(
                "{error}{}",
                if errors.is_empty() {
                    String::new()
                } else {
                    format!("\n{}", errors.join("\n"))
                }
            ),
        ));
    }
    drop(tree);
    verify_tree(&destination, &artifacts.store.value().receipts[index])
        .map_err(|error| io::Error::other(format!("The published update changed before handoff: {error}. It was retained without selecting it.")))
}
