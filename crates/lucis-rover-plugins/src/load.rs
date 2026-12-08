use crate::{Manifest, Plugin, WasmModule, short};
use lucis_rover_platform::fs::open_snapshot;
use std::{io::Read, path::Path};

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAX_WASM_BYTES: u64 = 64 * 1024 * 1024;
const MAX_SCAN_BYTES: u64 = 256 * 1024 * 1024;

impl Plugin {
    pub fn load(dir: &Path) -> Self {
        Loader::new(&|| false).load(dir)
    }
}

pub(super) struct Loader<'a> {
    cancel: &'a dyn Fn() -> bool,
    remaining: u64,
}

impl<'a> Loader<'a> {
    pub(super) fn new(cancel: &'a dyn Fn() -> bool) -> Self {
        Self {
            cancel,
            remaining: MAX_SCAN_BYTES,
        }
    }

    pub(super) fn load(&mut self, dir: &Path) -> Plugin {
        let mut plugin = Plugin {
            dir: dir.to_path_buf(),
            manifest: None,
            wasm: None,
            error: None,
        };
        let text = match self
            .read(&dir.join("plugin.toml"), MAX_MANIFEST_BYTES)
            .and_then(|bytes| String::from_utf8(bytes).map_err(|error| error.to_string()))
        {
            Ok(text) => text,
            Err(error) => {
                plugin.error = Some(short(format!("can't read plugin.toml: {error}")));
                return plugin;
            }
        };
        let manifest = match Manifest::parse(&text) {
            Ok(manifest) => manifest,
            Err(error) => {
                plugin.error = Some(short(format!("plugin.toml: {error}")));
                return plugin;
            }
        };
        if let Some(file) = &manifest.wasm {
            let result = self
                .read(&dir.join(file), MAX_WASM_BYTES)
                .and_then(|bytes| {
                    if (self.cancel)() {
                        Err("Plugin loading cancelled.".into())
                    } else {
                        WasmModule::new(&bytes)
                    }
                });
            match result {
                Ok(wasm) => {
                    let missing = [
                        ("preview", !manifest.previews.is_empty()),
                        ("column", !manifest.columns.is_empty()),
                    ]
                    .into_iter()
                    .find(|(name, used)| *used && !wasm.exports(name));
                    match missing {
                        Some((name, _)) => {
                            plugin.error = Some(short(format!("{file} doesn't export `{name}`")));
                        }
                        None => plugin.wasm = Some(wasm),
                    }
                }
                Err(error) => plugin.error = Some(short(format!("can't load {file}: {error}"))),
            }
        }
        plugin.manifest = Some(manifest);
        plugin
    }

    fn read(&mut self, path: &Path, limit: u64) -> Result<Vec<u8>, String> {
        if (self.cancel)() {
            return Err("Plugin loading cancelled.".into());
        }
        let file = open_snapshot(path).map_err(|error| error.to_string())?;
        let metadata = file.metadata().map_err(|error| error.to_string())?;
        if !metadata.is_file() {
            return Err("plugin input is not a regular file".into());
        }
        let allowed = limit.min(self.remaining);
        if metadata.len() > allowed {
            return Err(limit_error(limit, self.remaining));
        }
        self.read_from(file, limit)
    }

    fn read_from(&mut self, mut reader: impl Read, limit: u64) -> Result<Vec<u8>, String> {
        let allowed = limit.min(self.remaining);
        let limit_error = limit_error(limit, self.remaining);
        let mut bytes = Vec::new();
        let mut buffer = [0; 32 * 1024];
        loop {
            if (self.cancel)() {
                return Err("Plugin loading cancelled.".into());
            }
            let count = (allowed + 1 - bytes.len() as u64).min(buffer.len() as u64) as usize;
            let read = match reader.read(&mut buffer[..count]) {
                Ok(0) => break,
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.to_string()),
            };
            self.remaining = self.remaining.saturating_sub(read as u64);
            bytes.extend_from_slice(&buffer[..read]);
            if bytes.len() as u64 > allowed {
                return Err(limit_error);
            }
        }
        if (self.cancel)() {
            return Err("Plugin loading cancelled.".into());
        }
        Ok(bytes)
    }
}

fn limit_error(file: u64, remaining: u64) -> String {
    if remaining < file {
        format!("catalog input limit exceeded ({remaining} bytes remaining)")
    } else {
        format!("file input limit exceeded ({file} bytes)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Temp;
    use std::{
        io::{self, Cursor},
        sync::atomic::{AtomicBool, Ordering},
    };

    #[test]
    fn oversized_modules_fail_before_compilation_without_losing_the_manifest() {
        let temp = Temp::new();
        std::fs::write(
            temp.0.join("plugin.toml"),
            "id = 'large-module'\nname = 'Large module'\nwasm = 'large.wasm'",
        )
        .unwrap();
        let file = std::fs::File::create_new(temp.0.join("large.wasm")).unwrap();
        file.set_len(MAX_WASM_BYTES + 1).unwrap();
        drop(file);
        let plugin = Plugin::load(&temp.0);
        assert_eq!(plugin.manifest.as_ref().unwrap().id, "large-module");
        assert!(plugin.wasm.is_none());
        assert!(
            plugin
                .error
                .as_deref()
                .is_some_and(|error| error.contains("input limit"))
        );
    }

    #[test]
    fn probe_reads_charge_the_catalog_budget_and_cancelled_interruptions_do_not_spin() {
        let mut loader = Loader::new(&|| false);
        loader.remaining = 3;
        assert!(
            loader
                .read_from(Cursor::new(b"1234"), 10)
                .unwrap_err()
                .contains("catalog input limit")
        );
        assert_eq!(loader.remaining, 0);

        struct Interrupted<'a> {
            cancelled: &'a AtomicBool,
            calls: usize,
        }
        impl Read for Interrupted<'_> {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                self.calls += 1;
                assert_eq!(self.calls, 1, "A cancelled Interrupted read was retried");
                self.cancelled.store(true, Ordering::Release);
                Err(io::ErrorKind::Interrupted.into())
            }
        }
        let cancelled = AtomicBool::new(false);
        let cancel = || cancelled.load(Ordering::Acquire);
        let mut loader = Loader::new(&cancel);
        let reader = Interrupted {
            cancelled: &cancelled,
            calls: 0,
        };
        assert!(
            loader
                .read_from(reader, 10)
                .unwrap_err()
                .contains("cancelled")
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_paths_and_snapshot_leases_protect_the_selected_manifest() {
        use lucis_rover_platform::fs::{open_for_update, os_path};
        let temp = Temp::new();
        let selected = temp.0.join("native. ");
        let alias = temp.0.join("native");
        for (dir, id) in [(&selected, "selected"), (&alias, "alias")] {
            std::fs::create_dir(os_path(dir)).unwrap();
            std::fs::write(
                os_path(&dir.join("plugin.toml")),
                format!("id = '{id}'\nname = '{id}'"),
            )
            .unwrap();
        }
        let manifest = selected.join("plugin.toml");
        let bytes = crate::read_prefix(&manifest, MAX_MANIFEST_BYTES).unwrap();
        assert_eq!(Plugin::load(&selected).id(), "selected");
        let writer = open_for_update(&manifest).unwrap();
        let unavailable = Plugin::load(&selected);
        assert!(unavailable.ok().is_none());
        assert!(
            unavailable
                .error
                .as_deref()
                .is_some_and(|error| error.contains("can't read"))
        );
        drop(writer);
        assert_eq!(Plugin::load(&selected).id(), "selected");
        assert_eq!(
            crate::read_prefix(&manifest, MAX_MANIFEST_BYTES).unwrap(),
            bytes
        );
        assert_eq!(Plugin::load(&alias).id(), "alias");
    }
}
