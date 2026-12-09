use std::io;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct State {
    // Missing choice metadata is not the same as an explicit null.
    #[serde(deserialize_with = "Option::<String>::deserialize")]
    pub current: Option<String>,
    /// Versions that crashed on their first start; never chosen automatically.
    pub bad: Vec<String>,
}

impl State {
    pub(super) fn validate(&self) -> io::Result<()> {
        if self
            .current
            .iter()
            .chain(&self.bad)
            .all(|version| super::valid_version(version))
        {
            Ok(())
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "The saved app version metadata contains an invalid version name.",
            ))
        }
    }
}

#[cfg(windows)]
pub struct VersionStore(lucis_rover_services::persistence::JsonStore<State>);

#[cfg(windows)]
impl VersionStore {
    pub(super) fn open(path: &std::path::Path) -> io::Result<Self> {
        let open = || {
            let store = lucis_rover_services::persistence::JsonStore::open(
                path,
                1024 * 1024,
                State::default(),
            )?;
            store.value().validate()?;
            if store.recovery()?.is_some() {
                return Err(io::Error::other(
                    "App version metadata has a recovery snapshot; repair it explicitly before starting or changing versions.",
                ));
            }
            Ok(Self(store))
        };
        open().map_err(|error: io::Error| {
            io::Error::new(
                error.kind(),
                format!(
                    "Couldn't read app version metadata at {}: {error}. It was not replaced or reset.",
                    path.display()
                ),
            )
        })
    }

    pub fn state(&self) -> &State {
        self.0.value()
    }

    pub fn select(&mut self, version: &str) -> io::Result<()> {
        require_version(version)?;
        let state = self.0.edit()?;
        state.current = Some(version.to_owned());
        state.bad.retain(|bad| bad != version);
        Ok(())
    }

    pub fn mark_failed(&mut self, version: &str) -> io::Result<()> {
        require_version(version)?;
        let state = self.0.edit()?;
        if !state.bad.iter().any(|bad| bad == version) {
            state.bad.push(version.to_owned());
        }
        if state.current.as_deref() == Some(version) {
            state.current = None;
        }
        Ok(())
    }

    pub fn forget_missing_failures(&mut self, installed: &[String]) -> io::Result<bool> {
        if self.state().bad.iter().all(|bad| installed.contains(bad)) {
            return Ok(false);
        }
        self.0.edit()?.bad.retain(|bad| installed.contains(bad));
        Ok(true)
    }

    pub fn save(&mut self) -> io::Result<()> {
        self.0.save()
    }
}

#[cfg(windows)]
fn require_version(version: &str) -> io::Result<()> {
    if super::valid_version(version) {
        Ok(())
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The requested app version name is invalid.",
        ))
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{Layout, STATE};
    use std::{fs, path::PathBuf};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let suffix = lucis_rover_platform::random::bytes::<16>().unwrap();
            let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
            let root = std::env::temp_dir().join(format!("lucis-version-store-{suffix}"));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn layout(&self) -> Layout {
            Layout::new(&self.0)
        }

        fn path(&self) -> PathBuf {
            self.0.join(STATE)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for entry in fs::read_dir(&self.0).unwrap() {
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }

    #[test]
    fn invalid_or_pending_recovery_metadata_is_preserved_instead_of_defaulted() {
        let fixture = Fixture::new();
        for bytes in [
            b"{]".as_slice(),
            b"{}",
            br#"{"current":null}"#,
            br#"{"bad":[]}"#,
            br#"{"current":"0.2.0","bad":[],"future_policy":"keep"}"#,
            br#"{"current":"..\\other","bad":[]}"#,
            br#"{"current":null,"bad":["0.2.0\\other"]}"#,
        ] {
            fs::write(fixture.path(), bytes).unwrap();
            assert!(fixture.layout().load().is_err());
            assert_eq!(fs::read(fixture.path()).unwrap(), bytes);
        }
        let original = br#"{"current":"0.1.0","bad":[]}"#;
        fs::write(fixture.path(), original).unwrap();
        let mut pending = fixture.layout().load().unwrap();
        pending.select("0.2.0").unwrap();
        let recovery = pending.0.export_recovery().unwrap();
        let saved_recovery = fs::read(&recovery).unwrap();
        assert!(fixture.layout().load().is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), original);
        assert_eq!(fs::read(recovery).unwrap(), saved_recovery);
    }

    #[test]
    fn fresh_metadata_initializes_without_overwriting_a_competing_version_choice() {
        let fixture = Fixture::new();
        let mut first = fixture.layout().load().unwrap();
        let mut stale = fixture.layout().load().unwrap();
        let legacy_temp = fixture.0.join("versions.json.tmp");
        fs::write(&legacy_temp, b"foreign temporary input").unwrap();
        first.select("0.1.0").unwrap();
        first.save().unwrap();
        let saved = fs::read(fixture.path()).unwrap();
        stale.select("0.2.0").unwrap();
        assert!(stale.save().is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), saved);
        assert_eq!(stale.state().current.as_deref(), Some("0.2.0"));
        assert_eq!(fs::read(legacy_temp).unwrap(), b"foreign temporary input");
        first.mark_failed("0.1.0").unwrap();
        first.save().unwrap();
        let restarted = fixture.layout().load().unwrap();
        assert_eq!(
            restarted.state(),
            &State {
                current: None,
                bad: vec!["0.1.0".to_owned()],
            }
        );
    }

    #[test]
    fn missing_inventory_and_invalid_selection_are_explicit_errors() {
        let fixture = Fixture::new();
        let mut versions = fixture.layout().load().unwrap();
        assert!(fixture.layout().installed().is_err());
        fs::write(fixture.layout().app_dir(), b"not a version directory").unwrap();
        assert!(fixture.layout().installed().is_err());
        assert!(versions.select("0.1.0\\elsewhere").is_err());
        assert!(versions.mark_failed("..\\elsewhere").is_err());
        assert!(!fixture.path().exists());
    }
}
