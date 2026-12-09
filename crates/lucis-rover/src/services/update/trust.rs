use super::Layout;
use lucis_rover_platform::sync::NamedMutex;
use lucis_rover_services::persistence::{JsonStore, lock_directory_writes};
use serde::{Deserialize, Serialize};

const TRUST: &str = "trust.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Trust {
    min_key_serial: u32,
}

pub(super) struct TrustStore {
    store: JsonStore<Trust>,
    _writes: NamedMutex,
}

impl TrustStore {
    pub(super) fn open(layout: &Layout) -> Result<Self, String> {
        let path = layout.root.join(TRUST);
        let open = || {
            let writes = lock_directory_writes(&layout.root)?;
            let store = JsonStore::open(&path, 64 * 1024, Trust::default())?;
            if store.recovery()?.is_some() {
                return Err(std::io::Error::other(
                    "A trust recovery snapshot requires explicit repair from known trusted metadata.",
                ));
            }
            Ok(Self {
                store,
                _writes: writes,
            })
        };
        open().map_err(|error: std::io::Error| {
            format!(
                "Couldn't read update trust at {}: {error}. Trust data was not replaced or reset.",
                path.display()
            )
        })
    }

    pub(super) fn minimum(&self) -> u32 {
        self.store.value().min_key_serial
    }

    /// Called only after the root-certified release key has passed verification.
    pub(super) fn raise(&mut self, serial: u32) -> Result<(), String> {
        if serial > self.minimum() {
            self.store
                .capture(&Trust {
                    min_key_serial: serial,
                })
                .map_err(|error| error.to_string())?;
        }
        self.store.save().map_err(|error| {
            format!(
                "Couldn't confirm update-key retirement: {error}. Installation was stopped; retirement may already be recorded. Inspect or retry trust persistence before installing. No lower trust value was written."
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_platform::fs::FileReference;
    use std::{fs, path::PathBuf, sync::mpsc, thread, time::Duration};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "lucis-update-trust-{:032x}",
                windows::core::GUID::new().unwrap().to_u128()
            ));
            fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn layout(&self) -> Layout {
            Layout::new(&self.0)
        }

        fn path(&self) -> PathBuf {
            self.0.join(TRUST)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for entry in fs::read_dir(&self.0).unwrap() {
                lucis_rover_ops::osfs::remove_file(&entry.unwrap().path()).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }

    #[test]
    fn corrupt_future_and_incomplete_trust_never_reset_retirement() {
        let fixture = Fixture::new();
        for original in [
            b"{]".as_slice(),
            b"{}",
            b"[]",
            br#"{"min_key_serial":null}"#,
            br#"{"min_key_serial":9,"future_policy":"keep"}"#,
        ] {
            fs::write(fixture.path(), original).unwrap();
            assert!(TrustStore::open(&fixture.layout()).is_err());
            assert_eq!(fs::read(fixture.path()).unwrap(), original);
        }
    }

    #[test]
    fn failed_retirement_preserves_previous_bytes_and_pending_publication() {
        let fixture = Fixture::new();
        let original = br#"{"min_key_serial":4}"#;
        fs::write(fixture.path(), original).unwrap();
        let mut trust = TrustStore::open(&fixture.layout()).unwrap();
        let reader = FileReference::open_snapshot(&fixture.path()).unwrap();
        assert!(trust.raise(9).is_err());
        assert_eq!(fs::read(fixture.path()).unwrap(), original);
        assert_eq!(trust.minimum(), 9);
        drop(reader);
        trust.raise(9).unwrap();
        let published = FileReference::open(&fixture.path()).unwrap();
        trust.raise(1).unwrap();
        assert!(published.matches_path(&fixture.path()).unwrap());
        drop(trust);
        assert_eq!(TrustStore::open(&fixture.layout()).unwrap().minimum(), 9);
    }

    #[test]
    fn cooperating_retirements_read_after_locking_and_keep_the_highest_floor() {
        let fixture = Fixture::new();
        fs::write(fixture.path(), br#"{"min_key_serial":4}"#).unwrap();
        let mut first = TrustStore::open(&fixture.layout()).unwrap();
        let other_layout = fixture.layout();
        let (entered, waiting) = mpsc::sync_channel(1);
        let worker = thread::spawn(move || {
            entered.send(()).unwrap();
            let mut other = TrustStore::open(&other_layout).unwrap();
            other.raise(5).unwrap();
            other.minimum()
        });
        waiting.recv_timeout(Duration::from_secs(5)).unwrap();
        thread::sleep(Duration::from_millis(50));
        assert!(!worker.is_finished());
        first.raise(9).unwrap();
        drop(first);
        assert_eq!(worker.join().unwrap(), 9);
        assert_eq!(TrustStore::open(&fixture.layout()).unwrap().minimum(), 9);
    }
}
