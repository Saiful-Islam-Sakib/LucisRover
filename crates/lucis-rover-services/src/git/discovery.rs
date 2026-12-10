use super::{CancelToken, Git, LatestQuery, Path, PathBuf, Wake};
use lucis_rover_ops::osfs;
use std::io;

#[derive(Default)]
enum State {
    #[default]
    Unknown,
    Ready(Option<PathBuf>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct RootSlot {
    state: State,
    query: LatestQuery<Result<Option<PathBuf>, String>>,
    wanted: bool,
}

impl RootSlot {
    pub(super) fn root(&self) -> Option<&Path> {
        match &self.state {
            State::Ready(root) => root.as_deref(),
            _ => None,
        }
    }

    pub(super) fn error(&self) -> Option<&str> {
        match &self.state {
            State::Failed(error) => Some(error),
            _ => None,
        }
    }

    pub(super) fn is_busy(&self) -> bool {
        self.query.is_busy()
    }

    pub(super) fn begin_frame(&mut self, folder: &Path) -> Vec<String> {
        self.wanted = false;
        let update = self.query.poll();
        let mut notices = Vec::new();
        if let Some(error) = update.retired_error {
            notices.push(format!(
                "A retired Git discovery request for {} failed: {error}",
                folder.display()
            ));
        }
        if let Some(result) = update.value {
            self.state = match result.map_err(|error| error.to_string()).and_then(|r| r) {
                Ok(root) => State::Ready(root),
                Err(error) => {
                    let message = format!(
                        "Couldn't find the Git repository for {}: {error}",
                        folder.display()
                    );
                    notices.push(message.clone());
                    State::Failed(message)
                }
            };
        }
        notices
    }

    pub(super) fn end_frame(&mut self) {
        if !self.wanted {
            self.query.cancel();
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.state = State::Unknown;
        self.query.cancel();
    }
}

impl Git {
    pub(super) fn lookup(&mut self, folder: &Path, wake: &Wake) -> Result<Option<PathBuf>, String> {
        // Keep the existing policy: no periodic Git commands on shares, WSL or pages.
        if folder.to_string_lossy().starts_with(r"\\") || lucis_rover_core::path::is_page(folder) {
            return Ok(None);
        }
        let path = folder.to_path_buf();
        self.lookup_using(folder, wake, move |cancel| find_root(&path, cancel))
    }

    pub(super) fn lookup_using(
        &mut self,
        folder: &Path,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Option<PathBuf>, String> + Send + 'static,
    ) -> Result<Option<PathBuf>, String> {
        if let Some(slot) = self.roots.get_mut(folder) {
            slot.wanted = true;
            match &slot.state {
                State::Ready(root) => return Ok(root.clone()),
                State::Failed(_) => return Ok(None),
                State::Unknown if slot.query.is_busy() => return Ok(None),
                State::Unknown => {}
            }
        }
        if self.defer(wake) {
            return Ok(None);
        }
        let slot = self.roots.entry(folder.to_path_buf()).or_default();
        slot.wanted = true;
        slot.query
            .request("git-root", wake, work)
            .map_err(|error| {
                let message = format!(
                    "Couldn't find the Git repository for {}: {error}",
                    folder.display()
                );
                slot.state = State::Failed(message.clone());
                message
            })?;
        Ok(None)
    }
}

pub(super) fn find_root(folder: &Path, cancel: &CancelToken) -> Result<Option<PathBuf>, String> {
    for ancestor in folder.ancestors() {
        if cancel.is_cancelled() {
            return Err("Git discovery cancelled.".into());
        }
        let marker = ancestor.join(".git");
        match osfs::metadata(&marker) {
            Ok(_) => return Ok(Some(ancestor.to_path_buf())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(format!("Couldn't inspect {}: {error}", marker.display()));
            }
        }
    }
    Ok(None)
}
