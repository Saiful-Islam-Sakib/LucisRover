use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// A unique temporary folder removed on drop.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(tag: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "lucis-rover-ops-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = crate::platform::remove_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = crate::platform::remove_all(&self.0);
    }
}

/// Creates the empty folder `dir` with NTFS per-directory case sensitivity, for opt-in tests.
/// fsutil exits zero even on failure, so the result is confirmed with a query.
#[cfg(windows)]
pub fn case_sensitive_dir(dir: &Path) {
    assert_eq!(
        std::env::var("LUCIS_ROVER_ALLOW_CASE_SENSITIVE_TESTS").as_deref(),
        Ok("1"),
        "Set LUCIS_ROVER_ALLOW_CASE_SENSITIVE_TESTS=1 (needs the WSL feature and fsutil)"
    );
    std::fs::create_dir(dir).unwrap();
    let fsutil = |action: &str| {
        let mut command = std::process::Command::new("fsutil");
        command.args(["file", action]).arg(dir);
        if action.starts_with("set") {
            command.arg("enable");
        }
        String::from_utf8_lossy(&command.output().unwrap().stdout).into_owned()
    };
    fsutil("setCaseSensitiveInfo");
    let state = fsutil("queryCaseSensitiveInfo");
    assert!(state.contains("enabled"), "{state}");
}
