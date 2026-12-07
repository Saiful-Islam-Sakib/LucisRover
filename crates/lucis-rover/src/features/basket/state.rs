//! Feature state and non-rendering logic.

use lucis_rover_ops::plan::Kind;
use std::path::{Path, PathBuf};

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
