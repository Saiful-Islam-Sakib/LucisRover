//! Operation-correlated native recycle receipts; app-owned direct-path composition.

#![forbid(unsafe_code)]

use lucis_rover_core::tasks::CancelToken;
use lucis_rover_ops::platform::TrashResult;
use std::path::PathBuf;

pub(super) use lucis_rover_platform::fs::recycle::shell::data_path;

pub(super) fn trash(paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
    lucis_rover_platform::fs::recycle::shell::trash(paths, cancel, super::winops::recycle_directly)
}
