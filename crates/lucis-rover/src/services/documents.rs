//! Native-aware bounded document reads with metadata from the same opened file.

use lucis_rover_content::extract::{self, Kind};
use lucis_rover_platform::fs;
use std::{
    fmt, io,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

pub(crate) use extract::Extracted;

#[derive(Clone, Copy)]
pub(crate) enum TextPolicy {
    /// Known formats retain their indexed prefix; unknown files use the text fallback.
    Document,
    /// Plain text retains its complete contents within the caller's byte bound.
    Full(u64),
}

pub(crate) struct Document {
    pub metadata: std::fs::Metadata,
    pub contents: Extracted,
    /// False also when the filesystem cannot establish that this object has a single link.
    pub single_link: bool,
}

pub(crate) fn read(path: &Path, policy: TextPolicy, cancel: &AtomicBool) -> io::Result<Document> {
    check(cancel)?;
    let file = fs::open_snapshot(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Document reads require a regular file",
        ));
    }
    let single_link = matches!(fs::link_count(&file), Ok(1));
    check(cancel)?;
    let kind = path
        .file_name()
        .and_then(|name| extract::kind_of(&extract::ext_of(&name.to_string_lossy())));
    let limit = match (kind, policy) {
        (Some(kind), _) if kind != Kind::Text => extract::max_bytes(kind),
        (_, TextPolicy::Full(limit)) => limit.min(extract::MAX_TEXT_BYTES),
        _ => extract::MAX_TEXT_BYTES,
    };
    let contents = if metadata.len() > limit {
        Extracted::TooLarge
    } else if let Some(kind) = kind
        && (kind != Kind::Text || matches!(policy, TextPolicy::Document))
    {
        extract::extract_reader_with_limit(kind, file, limit)?
    } else {
        let bytes = fs::read_bounded(file, limit)?;
        if bytes.len() as u64 > limit {
            Extracted::TooLarge
        } else {
            extract::decode_text(&bytes).map_or(Extracted::Binary, Extracted::Text)
        }
    };
    check(cancel)?;
    Ok(Document {
        metadata,
        contents,
        single_link,
    })
}

fn check(cancel: &AtomicBool) -> io::Result<()> {
    if cancel.load(Ordering::Acquire) {
        Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "Document read cancelled",
        ))
    } else {
        Ok(())
    }
}

#[derive(Default)]
pub(crate) struct ReadErrors {
    count: usize,
    examples: Vec<String>,
}

impl ReadErrors {
    pub fn record(&mut self, path: &Path, error: impl fmt::Display) {
        self.count += 1;
        if self.examples.len() < 12 {
            let message = format!("{}: {error}", path.display());
            let mut chars = message.chars();
            let mut example: String = chars.by_ref().take(1_024).collect();
            if chars.next().is_some() {
                example.push_str("...");
            }
            self.examples.push(example);
        }
    }

    pub fn message(&self) -> Option<String> {
        if self.count == 0 {
            return None;
        }
        let omitted = self.count - self.examples.len();
        let more = if omitted == 0 {
            String::new()
        } else {
            format!("\n{omitted} more source errors.")
        };
        Some(format!(
            "{} content-source error(s):\n{}{more}",
            self.count,
            self.examples.join("\n")
        ))
    }

    pub fn into_result(self) -> Result<(), String> {
        self.message().map_or(Ok(()), Err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, path::PathBuf, time::SystemTime};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let stamp = SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("lucis-documents-{}-{stamp}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = lucis_rover_ops::platform::remove_all(&self.0) {
                eprintln!("Couldn't clean owned document fixture: {error}");
            }
        }
    }

    #[test]
    fn plain_text_and_document_prefix_policies_remain_distinct() {
        let fixture = Fixture::new();
        let text = format!(
            "{}needle after the indexed prefix",
            "a".repeat(extract::MAX_CHARS)
        );
        let known = fixture.0.join("notes.txt");
        let fallback = fixture.0.join("notes.unknown");
        fs::write(&known, &text).unwrap();
        fs::write(&fallback, &text).unwrap();
        let cancel = AtomicBool::new(false);
        for (path, policy, whole) in [
            (&known, TextPolicy::Full(8 * 1024 * 1024), true),
            (&known, TextPolicy::Document, false),
            (&fallback, TextPolicy::Document, true),
        ] {
            let document = read(path, policy, &cancel).unwrap();
            assert_eq!(document.metadata.len(), text.len() as u64);
            let Extracted::Text(actual) = document.contents else {
                panic!("An ordinary owned text source was not decoded")
            };
            if whole {
                assert_eq!(actual, text);
            } else {
                assert!(!actual.contains("needle"));
            }
        }
    }

    #[test]
    fn source_limits_binary_errors_and_cancellation_remain_distinct() {
        let fixture = Fixture::new();
        let path = fixture.0.join("notes.txt");
        let cancel = AtomicBool::new(false);
        fs::write(&path, b"readable text beyond the requested bound").unwrap();
        assert_eq!(
            read(&path, TextPolicy::Full(8), &cancel).unwrap().contents,
            Extracted::TooLarge
        );
        fs::write(&path, [0u8; 32]).unwrap();
        assert_eq!(
            read(&path, TextPolicy::Document, &cancel).unwrap().contents,
            Extracted::Binary
        );
        let corrupt = fixture.0.join("broken.docx");
        fs::write(&corrupt, b"not a zip").unwrap();
        assert!(read(&corrupt, TextPolicy::Document, &cancel).is_err());
        assert!(read(&fixture.0, TextPolicy::Document, &cancel).is_err());
        let missing = fixture.0.join("missing.txt");
        assert!(read(&missing, TextPolicy::Document, &cancel).is_err());
        cancel.store(true, Ordering::Release);
        assert!(matches!(
            read(&missing, TextPolicy::Document, &cancel),
            Err(error) if error.kind() == io::ErrorKind::Interrupted
        ));
    }
}
