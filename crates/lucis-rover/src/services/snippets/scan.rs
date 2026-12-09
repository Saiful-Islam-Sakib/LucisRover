use super::SNIPPET_WIDTH;
use crate::services::documents::{self, TextPolicy};
use lucis_rover_content::extract;
use lucis_rover_core::tasks::CancelToken;
use std::{io, path::Path};

pub(super) fn read(
    path: &Path,
    terms: &[String],
    cancel: &CancelToken,
) -> Result<Option<String>, String> {
    let text = documents::read(path, TextPolicy::Document, cancel.flag())
        .map_err(|error| error.to_string())?
        .contents
        .into_text();
    check(cancel).map_err(|error| error.to_string())?;
    let line = text.and_then(|text| extract::snippet(&text, terms, SNIPPET_WIDTH));
    check(cancel).map_err(|error| error.to_string())?;
    Ok(line)
}

fn check(cancel: &CancelToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Content-snippet request cancelled",
        ))
    } else {
        Ok(())
    }
}
