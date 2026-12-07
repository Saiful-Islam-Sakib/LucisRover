//! Feature state and non-rendering logic.

use crate::zipjob::{Pack, PackFormat};
use lucis_rover_ops::names::invalid_name_reason;
use std::path::PathBuf;

pub(crate) struct PackDialog {
    pub(super) sources: Vec<PathBuf>,
    pub(super) dir: PathBuf,
    pub(super) name: String,
    pub(super) pack: Pack,
    pub(super) show_password: bool,
    pub(super) error: Option<String>,
    pub(super) focus: bool,
}

impl PackDialog {
    pub(super) fn destination(&mut self) -> Result<PathBuf, String> {
        let typed = self.name.trim().to_owned();
        let (stem, typed_format) = split_format(&typed);
        let stem = stem.trim_end().to_owned();
        if let Some(format) = typed_format {
            self.pack.format = format;
        }
        let file = format!("{stem}{}", self.pack.format.ext());
        let dest = self.dir.join(&file);
        let error = invalid_name_reason(&stem).map(str::to_owned).or_else(|| {
            std::fs::symlink_metadata(&dest)
                .is_ok()
                .then(|| format!("\"{file}\" already exists here."))
        });
        error.map_or(Ok(dest), Err)
    }
}

/// Splits a typed extension off the name: "backup.tar.gz" gives ("backup", tar.gz).
pub(super) fn split_format(name: &str) -> (&str, Option<PackFormat>) {
    match PackFormat::of_name(name) {
        Some(f) => (&name[..name.len() - f.ext().len()], Some(f)),
        None => (name, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_extensions_pick_the_format() {
        assert_eq!(
            split_format("backup.tar.gz"),
            ("backup", Some(PackFormat::TarGz))
        );
        assert_eq!(split_format("a.TAR"), ("a", Some(PackFormat::Tar)));
        assert_eq!(split_format("x.7z"), ("x", Some(PackFormat::SevenZ)));
        assert_eq!(split_format("report v2"), ("report v2", None));
    }
}
