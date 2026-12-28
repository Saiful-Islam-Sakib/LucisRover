//! Keeps the installer's per-user Apps & features entry in step with the version that runs.
//! Setup writes `DisplayVersion` and `DisplayName` once; an in-app update installs a new version
//! folder without setup, so the entry would keep showing the old version.

use std::{ffi::OsString, fs, io, path::Path};

use crate::Layout;

/// The installer's `AppId` with Inno Setup's `_is1` suffix (`installer/lucis-rover.iss`).
pub const UNINSTALL_ID: &str = "{6F1C2B9E-3D4A-4C8E-9B7F-2A5D8E1C4B60}_is1";
/// The installer's `AppVerName` without the version.
const DISPLAY_NAME: &str = "Lucis Rover";
/// Names earlier setups wrote; an entry still showing one is renamed too.
const EARLIER_NAMES: [&str; 1] = ["Lucis Rover File Manager"];

/// The values of one uninstall entry.
pub trait EntryValues {
    fn string(&self, name: &str) -> io::Result<Option<OsString>>;
    fn set_string(&self, name: &str, value: &str) -> io::Result<()>;
}

impl EntryValues for lucis_rover_platform::uninstall_entry::UninstallEntry {
    fn string(&self, name: &str) -> io::Result<Option<OsString>> {
        Self::string(self, name)
    }

    fn set_string(&self, name: &str, value: &str) -> io::Result<()> {
        Self::set_string(self, name, value)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntrySync {
    /// No per-user entry: a portable copy, or a per-machine install that setup keeps current.
    NoEntry,
    /// The entry belongs to an install in another folder.
    OtherInstall,
    AlreadyCurrent,
    Updated,
}

impl Layout {
    /// Points the per-user uninstall entry of this install at `version`.
    pub fn sync_uninstall_entry(&self, version: &str) -> io::Result<EntrySync> {
        match lucis_rover_platform::uninstall_entry::UninstallEntry::open_user(UNINSTALL_ID)? {
            Some(entry) => sync_entry(&entry, &self.root, version),
            None => Ok(EntrySync::NoEntry),
        }
    }
}

pub fn sync_entry(entry: &impl EntryValues, root: &Path, version: &str) -> io::Result<EntrySync> {
    let Some(location) = entry.string("InstallLocation")? else {
        return Ok(EntrySync::OtherInstall);
    };
    if !same_folder(Path::new(&location), root) {
        return Ok(EntrySync::OtherInstall);
    }
    let mut changed = false;
    if entry.string("DisplayVersion")?.as_deref() != Some(version.as_ref()) {
        entry.set_string("DisplayVersion", version)?;
        changed = true;
    }
    // Only a name setup wrote is replaced, so a name someone changed on purpose stays.
    let name = format!("{DISPLAY_NAME} {version}");
    if let Some(current) = entry.string("DisplayName")?
        && current != name.as_str()
        && current.to_str().is_some_and(|text| {
            std::iter::once(DISPLAY_NAME)
                .chain(EARLIER_NAMES)
                .filter_map(|setup_name| text.strip_prefix(setup_name)?.strip_prefix(' '))
                .any(crate::valid_version)
        })
    {
        entry.set_string("DisplayName", &name)?;
        changed = true;
    }
    Ok(if changed {
        EntrySync::Updated
    } else {
        EntrySync::AlreadyCurrent
    })
}

/// Setup writes the folder with a trailing backslash and the app may see a short or differently
/// cased path, so both are resolved before they are compared. A folder that doesn't resolve is
/// never treated as this install.
fn same_folder(a: &Path, b: &Path) -> bool {
    match (fs::canonicalize(a), fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::BTreeMap};

    #[derive(Default)]
    struct Fake(RefCell<BTreeMap<String, String>>);

    impl Fake {
        fn with(values: &[(&str, &str)]) -> Self {
            Self(RefCell::new(
                values
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                    .collect(),
            ))
        }

        fn get(&self, name: &str) -> Option<String> {
            self.0.borrow().get(name).cloned()
        }
    }

    impl EntryValues for Fake {
        fn string(&self, name: &str) -> io::Result<Option<OsString>> {
            Ok(self.get(name).map(OsString::from))
        }

        fn set_string(&self, name: &str, value: &str) -> io::Result<()> {
            self.0
                .borrow_mut()
                .insert(name.to_owned(), value.to_owned());
            Ok(())
        }
    }

    /// An owned temporary install folder, removed when the test ends.
    struct Install(std::path::PathBuf);

    impl Install {
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Install {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn install() -> Install {
        let suffix = lucis_rover_platform::random::bytes::<16>().unwrap();
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let dir = std::env::temp_dir().join(format!("lucis-uninstall-entry-{suffix}"));
        fs::create_dir(&dir).unwrap();
        Install(dir)
    }

    #[test]
    fn an_in_app_update_moves_the_entry_to_the_running_version() {
        let root = install();
        let location = format!("{}\\", root.path().display());
        let entry = Fake::with(&[
            ("InstallLocation", &location),
            ("DisplayVersion", "0.1.2"),
            ("DisplayName", "Lucis Rover File Manager 0.1.2"),
        ]);
        assert_eq!(
            sync_entry(&entry, root.path(), "0.1.3").unwrap(),
            EntrySync::Updated
        );
        assert_eq!(entry.get("DisplayVersion").unwrap(), "0.1.3");
        assert_eq!(entry.get("DisplayName").unwrap(), "Lucis Rover 0.1.3");
        assert_eq!(
            sync_entry(&entry, root.path(), "0.1.3").unwrap(),
            EntrySync::AlreadyCurrent
        );
    }

    #[test]
    fn entries_of_other_folders_and_renamed_entries_are_left_alone() {
        let (root, other) = (install(), install());
        let entry = Fake::with(&[
            ("InstallLocation", &other.path().display().to_string()),
            ("DisplayVersion", "0.1.2"),
        ]);
        assert_eq!(
            sync_entry(&entry, root.path(), "0.1.3").unwrap(),
            EntrySync::OtherInstall
        );
        assert_eq!(entry.get("DisplayVersion").unwrap(), "0.1.2");

        let missing = root.path().join("removed");
        let entry = Fake::with(&[("InstallLocation", &missing.display().to_string())]);
        assert_eq!(
            sync_entry(&entry, &missing, "0.1.3").unwrap(),
            EntrySync::OtherInstall
        );
        let entry = Fake::with(&[("DisplayVersion", "0.1.2")]);
        assert_eq!(
            sync_entry(&entry, root.path(), "0.1.3").unwrap(),
            EntrySync::OtherInstall
        );

        let entry = Fake::with(&[
            ("InstallLocation", &root.path().display().to_string()),
            ("DisplayVersion", "0.1.2"),
            ("DisplayName", "Lucis Rover (work laptop)"),
        ]);
        assert_eq!(
            sync_entry(&entry, root.path(), "0.1.3").unwrap(),
            EntrySync::Updated
        );
        assert_eq!(
            entry.get("DisplayName").unwrap(),
            "Lucis Rover (work laptop)"
        );
    }
}
