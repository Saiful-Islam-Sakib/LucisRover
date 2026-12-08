use super::SNIPPET_WIDTH;
use lucis_rover_content::extract;
use lucis_rover_core::tasks::CancelToken;
use lucis_rover_ops::osfs;
use std::{io, path::Path};

pub(super) fn read(
    path: &Path,
    terms: &[String],
    cancel: &CancelToken,
) -> Result<Option<String>, String> {
    let text = text(path, cancel).map_err(|error| error.to_string())?;
    check(cancel).map_err(|error| error.to_string())?;
    let line = text.and_then(|text| extract::snippet(&text, terms, SNIPPET_WIDTH));
    check(cancel).map_err(|error| error.to_string())?;
    Ok(line)
}

fn text(path: &Path, cancel: &CancelToken) -> io::Result<Option<String>> {
    check(cancel)?;
    let file = osfs::open_snapshot(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Content snippets require a regular file",
        ));
    }
    check(cancel)?;
    let kind = path
        .file_name()
        .and_then(|name| extract::kind_of(&extract::ext_of(&name.to_string_lossy())));
    if let Some(kind) = kind {
        return extract::extract_reader(kind, file);
    }
    if metadata.len() > extract::MAX_TEXT_BYTES {
        return Ok(None);
    }
    let bytes = osfs::read_bounded(file, extract::MAX_TEXT_BYTES)?;
    check(cancel)?;
    if bytes.len() as u64 > extract::MAX_TEXT_BYTES {
        return Ok(None);
    }
    Ok(extract::decode_text(&bytes))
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
