#![forbid(unsafe_code)]

use std::{io, path::Path};

mod pe;

/// All four on-disk fixed version fields, without compatibility shims or loading the image.
pub fn file_version(path: &Path) -> io::Result<Option<String>> {
    let mut input = super::open_snapshot(path)?;
    let length = input.metadata()?.len();
    pe::version(&mut input, length)
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString, fs, os::windows::ffi::OsStringExt, path::PathBuf, process::Command,
        time::Duration,
    };

    use super::*;

    struct Fixture {
        root: PathBuf,
        files: Vec<PathBuf>,
    }

    impl Fixture {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "lucis-version-{}-{:032x}",
                std::process::id(),
                windows::core::GUID::new().unwrap().to_u128()
            ));
            fs::create_dir(&root).unwrap();
            Self {
                root,
                files: Vec::new(),
            }
        }

        fn file(&mut self, name: impl AsRef<Path>) -> PathBuf {
            let path = self.root.join(name);
            self.files.push(path.clone());
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            for path in &self.files {
                if let Err(error) = fs::remove_file(super::super::os_path(path))
                    && error.kind() != io::ErrorKind::NotFound
                {
                    eprintln!("Couldn't clean owned version fixture {path:?}: {error}");
                }
            }
            if let Err(error) = fs::remove_dir(&self.root) {
                eprintln!(
                    "Couldn't remove owned version fixture {:?}: {error}",
                    self.root
                );
            }
        }
    }

    #[test]
    fn native_component_file_version_retains_the_fourth_field() {
        let source =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        let expected = crate::process::capture(
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "$v = [Diagnostics.FileVersionInfo]::GetVersionInfo($env:LUCIS_OWNED_VERSION_SOURCE); \
                     '{0}.{1}.{2}.{3}' -f $v.FileMajorPart,$v.FileMinorPart,$v.FileBuildPart,$v.FilePrivatePart",
                ])
                .env("LUCIS_OWNED_VERSION_SOURCE", &source),
            Duration::from_secs(60),
            None,
            16 * 1024,
        )
        .unwrap();
        assert!(expected.status.success(), "{}", expected.stderr);
        assert_eq!(
            file_version(&source).unwrap().as_deref(),
            Some(expected.stdout.trim())
        );
    }

    #[test]
    fn native_file_version_paths_preserve_literal_names_and_reject_nul_aliases() {
        let mut fixture = Fixture::new();
        let source =
            PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join(r"System32\cmd.exe");
        let expected = file_version(&source).unwrap();
        let selected = fixture.file(OsString::from_wide(&[
            b'v' as u16,
            0xD800,
            b'.' as u16,
            b'e' as u16,
            b'x' as u16,
            b'e' as u16,
            b'.' as u16,
        ]));
        fs::copy(&source, super::super::os_path(&selected)).unwrap();
        assert_eq!(file_version(&selected).unwrap(), expected);
        let nul = fixture.root.join("alias.exe\0other");
        let alias = fixture.file("alias.exe");
        fs::copy(&source, &alias).unwrap();
        assert_eq!(
            file_version(&nul).unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        assert_eq!(file_version(&alias).unwrap(), expected);
        let extensionless = fixture.file("extensionless");
        fs::copy(&source, &extensionless).unwrap();
        let shadow = fixture.file("extensionless.dll");
        fs::write(shadow, b"not the selected image").unwrap();
        assert_eq!(file_version(&extensionless).unwrap(), expected);
        let missing = fixture.root.join("missing.exe");
        assert_eq!(
            file_version(&missing).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        let root = fixture.root.clone();
        drop(fixture);
        assert!(!root.try_exists().unwrap());
    }
}
