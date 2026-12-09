//! Application scope policy over the shared native Everything transport.

#![forbid(unsafe_code)]

use std::path::Path;

pub(crate) use lucis_rover_platform::search::everything::*;

/// Quotes a folder for an Everything path filter (`"C:\x y\"`), so results stay below it.
pub(crate) fn scope(folder: &Path) -> String {
    let mut s = crate::index_svc::index_path(folder);
    s.push('\\');
    format!("\"{}\"", s.replace('"', ""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::atomic::AtomicBool};

    /// Needs Everything and an explicitly supplied, nonempty owned indexed folder.
    #[test]
    #[ignore]
    fn live_everything() {
        let root = std::env::var_os("LUCIS_ROVER_EVERYTHING_TEST_ROOT")
            .map(PathBuf::from)
            .expect("Set LUCIS_ROVER_EVERYTHING_TEST_ROOT to an owned indexed fixture folder");
        let cancel = AtomicBool::new(false);
        println!("{:?}", read_status(&cancel));
        let q = scope(&root);
        let QueryStatus::Ready(r) = query(&q, 0, 5, &cancel).unwrap() else {
            panic!("Live query was cancelled");
        };
        println!("total {} {:#?}", r.total, r.hits);
        assert!(!r.hits.is_empty());
    }
}
