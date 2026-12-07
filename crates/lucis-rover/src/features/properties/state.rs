//! Feature state and non-rendering logic.

use crate::props::Gather;
use std::path::PathBuf;

pub(crate) struct PropsWindow {
    pub paths: Vec<PathBuf>,
    pub(super) gather: Gather,
    pub(super) message: Option<String>,
    pub(super) linux: Option<LinuxEdit>,
}

/// The chmod/chown editor's state for a file inside WSL.
pub(super) struct LinuxEdit {
    pub(super) base: crate::wsl::LinuxMeta,
    pub(super) mode: u32,
    pub(super) user: String,
    pub(super) group: String,
    pub(super) recursive: bool,
    pub(super) as_root: bool,
    pub(super) busy: Option<std::sync::mpsc::Receiver<Result<(), String>>>,
}
