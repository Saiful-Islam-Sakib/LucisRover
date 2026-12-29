//! Feature state and non-rendering logic.

use crate::services::tasks::{LatestQuery, Wake};
use lucis_rover_ops::plan::Kind;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Found {
    Folder,
    File,
    Missing,
}

pub(super) fn look(p: &Path) -> Found {
    match std::fs::metadata(p) {
        Ok(m) if m.is_dir() => Found::Folder,
        Ok(_) => Found::File,
        Err(_) => Found::Missing,
    }
}

/// What a background check found for each basket item. The sidebar redraws every frame and an
/// item on an offline share or a stopped WSL can take many seconds to answer, so the view only
/// reads this map; it's refreshed whenever the basket changes.
#[derive(Default)]
pub(crate) struct Probe {
    query: LatestQuery<Vec<(PathBuf, Found)>>,
    asked: Vec<PathBuf>,
    /// Whether the window had focus last frame: items come and go (a share reconnects, a file is
    /// deleted) while the user is elsewhere, so coming back re-checks them. No timer, so an idle
    /// app never keeps waking WSL or a sleeping disk.
    focused: bool,
    pub(super) found: HashMap<PathBuf, Found>,
}

impl Probe {
    /// Takes a finished check and starts a new one if the basket changed; returns a failure to
    /// report.
    pub(super) fn refresh(
        &mut self,
        basket: &[PathBuf],
        focused: bool,
        wake: &Wake,
    ) -> Option<String> {
        let returned = focused && !self.focused;
        self.focused = focused;
        let update = self.query.poll();
        let mut error = update.retired_error.map(|e| e.to_string());
        match update.value {
            Some(Ok(found)) => self.found = found.into_iter().collect(),
            Some(Err(e)) => error = Some(e.to_string()),
            None => {}
        }
        if self.asked != basket || (returned && !self.query.is_busy() && !basket.is_empty()) {
            self.asked = basket.to_vec();
            let paths = self.asked.clone();
            if let Err(e) = self.query.request("basket-probe", wake, move |cancel| {
                paths
                    .into_iter()
                    .take_while(|_| !cancel.is_cancelled())
                    .map(|p| {
                        let found = look(&p);
                        (p, found)
                    })
                    .collect()
            }) {
                error = Some(e.to_string());
            }
        }
        error.map(|e| format!("Couldn't check the basket items: {e}"))
    }
}

/// `drop_hover` value meaning "the basket" while an item drag is over it.
pub(super) const DROP_TARGET: &str = "::basket";

pub(crate) fn is_drop_target(p: &Path) -> bool {
    p.as_os_str() == DROP_TARGET
}

pub(crate) enum BasketAction {
    Open(PathBuf),
    Reveal(PathBuf),
    Remove(usize),
    Clear,
    Transfer(Kind),
    Drag(PathBuf),
    DropHover,
}

/// Adds `paths` that aren't in `basket` yet; returns how many were new.
pub(super) fn merge(basket: &mut Vec<PathBuf>, paths: Vec<PathBuf>) -> usize {
    let before = basket.len();
    for p in paths {
        if !basket.contains(&p) {
            basket.push(p);
        }
    }
    basket.len() - before
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn look_tells_folders_files_and_missing_items_apart() {
        let dir = std::env::temp_dir().join(format!("lucis-basket-look-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        assert_eq!(look(&dir), Found::Folder);
        assert_eq!(look(&file), Found::File);
        assert_eq!(look(&dir.join("gone")), Found::Missing);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn merge_skips_duplicates() {
        let mut b = vec![PathBuf::from(r"C:\a")];
        let n = merge(
            &mut b,
            vec![
                PathBuf::from(r"C:\a"),
                PathBuf::from(r"D:\b"),
                PathBuf::from(r"D:\b"),
            ],
        );
        assert_eq!(n, 1);
        assert_eq!(b, [PathBuf::from(r"C:\a"), PathBuf::from(r"D:\b")]);
    }
}
