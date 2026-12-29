//! The full-text index: one tantivy document per file (lower-cased path key, body text), plus a
//! small state file of what's indexed (path → modified time and size) so the indexer can tell
//! new, changed and deleted files apart without opening the index.

use std::{
    collections::HashMap,
    fs,
    io::{self, Read, Write},
    ops::Bound,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use lucis_rover_platform::fs as native_fs;
use tantivy::{
    Index, IndexReader, IndexWriter, ReloadPolicy, SegmentReader, TantivyError, Term,
    collector::{Collector, SegmentCollector},
    directory::{Directory, error::LockError},
    query::{
        BooleanQuery, InvertedIndexRangeQuery, Occur, PhraseQuery, Query, RegexPhraseQuery,
        RegexQuery, TermQuery, wildcard_query_to_regex_str,
    },
    schema::{Field, IndexRecordOption, STORED, STRING, Schema, TEXT, Value},
    store::StoreReader,
};

mod directory;

/// What the index holds for one file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub mtime: u32,
    pub size: u64,
}

pub struct Store {
    directory: directory::CacheDirectory,
    index: Index,
    reader: IndexReader,
    writer: Option<IndexWriter>,
    key: Field,
    path: Field,
    body: Field,
    /// Lower-cased path → stamp, as of the last commit (plus pending changes).
    pub state: HashMap<String, Stamp>,
    pending: usize,
    state_path: PathBuf,
    /// The commit payload `state` matches; another process's commit changes it.
    payload: Option<String>,
    /// The commit payload the searches last reloaded to.
    seen: Option<String>,
}

/// Who writes the index, from [`Store::acquire`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    Writer,
    /// Another process writes it; `changed` when it committed since the last call.
    ReadOnly {
        changed: bool,
    },
}

const STATE: &str = "state.bin";
const STATE_MAGIC: &[u8; 8] = b"MPCSTAT1";
/// A new generation gets a separate cache directory, preserving older extraction results.
pub const CACHE_VERSION: &str = "3";
const MAX_STATE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_KEY_BYTES: usize = 128 * 1024;

fn schema() -> (Schema, Field, Field, Field) {
    let mut b = Schema::builder();
    let key = b.add_text_field("key", STRING);
    let path = b.add_text_field("path", STORED);
    let body = b.add_text_field("body", TEXT);
    (b.build(), key, path, body)
}

impl Store {
    /// Opens a recognized cache, or initializes an empty directory. Failures preserve it.
    pub fn open(dir: &Path) -> io::Result<Store> {
        Self::open_with(dir, false)
    }

    /// Explicitly discards cached documents/stamps after validating the format and schema.
    pub fn rebuild(dir: &Path) -> io::Result<Store> {
        Self::open_with(dir, true)
    }

    fn open_with(dir: &Path, rebuild: bool) -> io::Result<Store> {
        fs::create_dir_all(native_fs::os_path(dir))?;
        let version_path = dir.join("version");
        let version = match read_bounded_file(&version_path, 16) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(error),
        };
        match version {
            Some(version) if version == CACHE_VERSION.as_bytes() => {}
            Some(_) => {
                return Err(invalid_state(
                    "Unsupported content-cache version; files were preserved",
                ));
            }
            None => {
                if fs::read_dir(native_fs::os_path(dir))?
                    .next()
                    .transpose()?
                    .is_some()
                {
                    return Err(invalid_state(
                        "Unrecognized nonempty content-cache directory; files were preserved",
                    ));
                }
                let mut file = fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(native_fs::os_path(&version_path))?;
                file.write_all(CACHE_VERSION.as_bytes())?;
                file.flush()?;
            }
        }
        let (schema, key, path, body) = schema();
        let directory =
            directory::CacheDirectory::open(&native_fs::os_path(dir)).map_err(io::Error::other)?;
        let index = Index::open_or_create(directory.clone(), schema).map_err(io::Error::other)?;
        let reader: IndexReader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(io::Error::other)?;
        let payload = index.load_metas().map_err(io::Error::other)?.payload;
        let state_path = dir.join(STATE);
        let state = if rebuild {
            HashMap::new()
        } else {
            match read_state(&state_path, payload.as_deref()) {
                Ok(state) => state,
                Err(error)
                    if error.kind() == io::ErrorKind::NotFound
                        && reader.searcher().num_docs() == 0
                        && payload.is_none() =>
                {
                    HashMap::new()
                }
                Err(error) => return Err(error),
            }
        };
        let mut store = Store {
            directory,
            index,
            reader,
            writer: None,
            key,
            path,
            body,
            state,
            pending: 0,
            state_path,
            seen: payload.clone(),
            payload,
        };
        if rebuild && let Err(error) = store.clear() {
            return match store.close() {
                Ok(()) => Err(error),
                Err(closing) => Err(io::Error::new(
                    error.kind(),
                    format!("{error}; couldn't drain the content-cache writer: {closing}"),
                )),
            };
        }
        Ok(store)
    }

    /// Takes the writer lock unless another process (another window) holds it. Either way the
    /// searches see the latest commit afterwards.
    pub fn acquire(&mut self) -> io::Result<Access> {
        if self.writer.is_some() {
            return Ok(Access::Writer);
        }
        let writer = match self.index.writer_with_num_threads(1, 48_000_000) {
            Ok(writer) => Some(writer),
            Err(TantivyError::LockFailure(LockError::LockBusy, _)) => None,
            Err(error) => return Err(io::Error::other(error)),
        };
        self.reader.reload().map_err(io::Error::other)?;
        let payload = self.index.load_metas().map_err(io::Error::other)?.payload;
        let changed = payload != self.seen;
        self.seen.clone_from(&payload);
        let Some(writer) = writer else {
            return Ok(Access::ReadOnly { changed });
        };
        if payload != self.payload {
            // The other writer committed since this store read its state.
            self.state = read_state(&self.state_path, payload.as_deref())?;
            self.payload = payload;
        }
        self.writer = Some(writer);
        Ok(Access::Writer)
    }

    fn writer(&mut self) -> tantivy::Result<&mut IndexWriter> {
        if self.writer.is_none() {
            self.writer = Some(self.index.writer_with_num_threads(1, 48_000_000)?);
        }
        Ok(self.writer.as_mut().unwrap())
    }

    /// Adds or replaces a file's text. `text` is `None` for files that have no readable text;
    /// they're remembered so they aren't read again until they change.
    pub fn put(&mut self, path: &str, stamp: Stamp, text: Option<&str>) -> tantivy::Result<()> {
        if !valid_key(path) {
            return Err(tantivy::TantivyError::InvalidArgument(
                "Invalid or oversized content-cache path".into(),
            ));
        }
        let k = path.to_lowercase();
        if !valid_key(&k) {
            return Err(tantivy::TantivyError::InvalidArgument(
                "The normalized content-cache path is oversized".into(),
            ));
        }
        let (kf, pf, bf) = (self.key, self.path, self.body);
        let w = self.writer()?;
        w.delete_term(Term::from_field_text(kf, &k));
        if let Some(text) = text {
            let mut doc = tantivy::TantivyDocument::default();
            doc.add_text(kf, &k);
            doc.add_text(pf, path);
            doc.add_text(bf, text);
            w.add_document(doc)?;
        }
        self.state.insert(k, stamp);
        self.pending += 1;
        Ok(())
    }

    pub fn remove(&mut self, key: &str) -> tantivy::Result<()> {
        let kf = self.key;
        self.writer()?.delete_term(Term::from_field_text(kf, key));
        self.state.remove(key);
        self.pending += 1;
        Ok(())
    }

    pub fn pending(&self) -> usize {
        self.pending
    }

    /// Makes pending changes durable and searchable.
    pub fn commit(&mut self) -> io::Result<()> {
        if self.pending == 0 {
            return Ok(());
        }
        let state = encode_state(&self.state)?;
        let writer = self
            .writer
            .as_mut()
            .ok_or_else(|| io::Error::other("Content-cache changes have no writer"))?;
        let mut commit = writer.prepare_commit().map_err(io::Error::other)?;
        let payload = state_payload(&state);
        commit.set_payload(&payload);
        commit.commit().map_err(io::Error::other)?;
        self.seen = Some(payload.clone());
        self.payload = Some(payload);
        self.reader.reload().map_err(io::Error::other)?;
        self.directory.atomic_write(Path::new(STATE), &state)?;
        self.pending = 0;
        Ok(())
    }

    /// Forgets everything.
    pub fn clear(&mut self) -> io::Result<()> {
        let w = self.writer().map_err(io::Error::other)?;
        w.delete_all_documents().map_err(io::Error::other)?;
        self.state.clear();
        self.pending += 1;
        self.commit()
    }

    /// A searcher handle that other threads can use while indexing continues.
    pub fn reader(&self) -> Searcher {
        Searcher {
            reader: self.reader.clone(),
            index: self.index.clone(),
            key: self.key,
            path: self.path,
            body: self.body,
        }
    }

    /// Releases the writer after its indexing and merging work finishes. Does not commit.
    pub fn close(mut self) -> io::Result<()> {
        if let Some(writer) = self.writer.take() {
            writer.wait_merging_threads().map_err(io::Error::other)?;
        }
        Ok(())
    }
}

/// Searches the index from any thread.
#[derive(Clone)]
pub struct Searcher {
    reader: IndexReader,
    index: Index,
    key: Field,
    path: Field,
    body: Field,
}

impl Searcher {
    /// Paths of files containing every term, below `scope` (a folder path) when given. A term
    /// with spaces is a phrase; `*` and `?` are wildcards. At most `limit` paths.
    pub fn search(
        &self,
        terms: &[String],
        scope: Option<&str>,
        limit: usize,
        cancel: &AtomicBool,
    ) -> Result<Vec<String>, String> {
        let mut parts: Vec<(Occur, Box<dyn Query>)> = Vec::new();
        for t in terms {
            match self.term_query(t)? {
                Some(q) => parts.push((Occur::Must, q)),
                // A term with no words (only punctuation) can't match through the index.
                None => return Ok(Vec::new()),
            }
        }
        if parts.is_empty() {
            return Ok(Vec::new());
        }
        if let Some(scope) = scope {
            let mut lo = scope.to_lowercase();
            if !lo.ends_with('\\') {
                lo.push('\\');
            }
            let mut hi = lo.clone();
            hi.pop();
            hi.push(']'); // '\\' + 1
            parts.push((
                Occur::Must,
                Box::new(InvertedIndexRangeQuery::new(
                    Bound::Included(Term::from_field_text(self.key, &lo)),
                    Bound::Excluded(Term::from_field_text(self.key, &hi)),
                )),
            ));
        }
        let query = BooleanQuery::new(parts);
        let searcher = self.reader.searcher();
        let collector = Paths {
            path: self.path,
            limit,
        };
        let found = searcher
            .search(&query, &collector)
            .map_err(|e| e.to_string())?;
        if cancel.load(Ordering::Relaxed) {
            return Ok(Vec::new());
        }
        Ok(found)
    }

    fn term_query(&self, text: &str) -> Result<Option<Box<dyn Query>>, String> {
        let wild = text.contains(['*', '?']);
        let words = self.tokens(text, wild)?;
        Ok(match words.len() {
            0 => None,
            1 if wild => Some(Box::new(
                RegexQuery::from_pattern(&wildcard_query_to_regex_str(&words[0]), self.body)
                    .map_err(|e| e.to_string())?,
            )),
            1 => Some(Box::new(TermQuery::new(
                Term::from_field_text(self.body, &words[0]),
                IndexRecordOption::Basic,
            ))),
            _ if wild => Some(Box::new(RegexPhraseQuery::new(
                self.body,
                words
                    .iter()
                    .map(|w| wildcard_query_to_regex_str(w))
                    .collect(),
            ))),
            _ => Some(Box::new(PhraseQuery::new(
                words
                    .iter()
                    .map(|w| Term::from_field_text(self.body, w))
                    .collect(),
            ))),
        })
    }

    /// The words of `text` as the index spells them. With wildcards, splits on whitespace and
    /// lower-cases instead, so `*` and `?` survive.
    fn tokens(&self, text: &str, wild: bool) -> Result<Vec<String>, String> {
        if wild {
            return Ok(text
                .split(|c: char| !(c.is_alphanumeric() || c == '*' || c == '?'))
                .filter(|w| w.chars().any(char::is_alphanumeric))
                .map(str::to_lowercase)
                .collect());
        }
        let mut a = self
            .index
            .tokenizer_for_field(self.body)
            .map_err(|e| e.to_string())?;
        let mut s = a.token_stream(text);
        let mut out = Vec::new();
        while s.advance() {
            out.push(s.token().text.clone());
        }
        Ok(out)
    }

    /// Number of indexed files with text.
    pub fn docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }
}

/// Collects stored paths of matching documents, up to a limit.
struct Paths {
    path: Field,
    limit: usize,
}

struct SegPaths {
    store: StoreReader,
    path: Field,
    limit: usize,
    out: Vec<String>,
    error: Option<tantivy::TantivyError>,
}

impl Collector for Paths {
    type Fruit = Vec<String>;
    type Child = SegPaths;

    fn for_segment(&self, _: u32, seg: &SegmentReader) -> tantivy::Result<SegPaths> {
        Ok(SegPaths {
            store: seg.get_store_reader(16)?,
            path: self.path,
            limit: self.limit,
            out: Vec::new(),
            error: None,
        })
    }

    fn requires_scoring(&self) -> bool {
        false
    }

    fn merge_fruits(
        &self,
        fruits: Vec<tantivy::Result<Vec<String>>>,
    ) -> tantivy::Result<Vec<String>> {
        let mut all = Vec::new();
        for fruit in fruits {
            let paths = fruit?;
            let remaining = self.limit.saturating_sub(all.len());
            all.extend(paths.into_iter().take(remaining));
        }
        Ok(all)
    }
}

impl SegmentCollector for SegPaths {
    type Fruit = tantivy::Result<Vec<String>>;

    fn collect(&mut self, doc: u32, _score: f32) {
        if self.out.len() >= self.limit || self.error.is_some() {
            return;
        }
        let path = self
            .store
            .get::<tantivy::TantivyDocument>(doc)
            .and_then(|document| {
                document
                    .get_first(self.path)
                    .and_then(|value| value.as_str())
                    .filter(|path| valid_key(path))
                    .map(str::to_owned)
                    .ok_or_else(|| {
                        tantivy::TantivyError::SchemaError(format!(
                            "Content-index document {doc} has no valid stored path"
                        ))
                    })
            });
        match path {
            Ok(path) => self.out.push(path),
            Err(error) => self.error = Some(error),
        }
    }

    fn harvest(self) -> Self::Fruit {
        match self.error {
            Some(error) => Err(error),
            None => Ok(self.out),
        }
    }
}

fn read_bounded_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let file = native_fs::open_snapshot(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(invalid_state("Invalid or oversized content-cache metadata"));
    }
    let bytes = native_fs::read_bounded(file, limit)?;
    if bytes.len() as u64 > limit {
        return Err(invalid_state(
            "Content-cache metadata exceeds its read bound",
        ));
    }
    Ok(bytes)
}

fn state_payload(bytes: &[u8]) -> String {
    format!("lucis-content-state-v1:{}", blake3::hash(bytes).to_hex())
}

fn read_state(path: &Path, payload: Option<&str>) -> io::Result<HashMap<String, Stamp>> {
    let bytes = read_bounded_file(path, MAX_STATE_BYTES)?;
    if payload != Some(state_payload(&bytes).as_str()) {
        return Err(invalid_state(
            "The content-cache state doesn't match its committed documents; rebuild required",
        ));
    }
    decode_state(&bytes)
}

fn decode_state(bytes: &[u8]) -> io::Result<HashMap<String, Stamp>> {
    let mut r = io::Cursor::new(bytes);
    let mut magic = [0; 8];
    r.read_exact(&mut magic)?;
    if &magic != STATE_MAGIC {
        return Err(invalid_state("Invalid content-cache state header"));
    }
    let mut b4 = [0; 4];
    let mut b8 = [0; 8];
    r.read_exact(&mut b8)?;
    let n = u64::from_le_bytes(b8);
    if n > (bytes.len() as u64 - r.position()) / 17 {
        return Err(invalid_state("Truncated content-cache state records"));
    }
    let mut map = HashMap::new();
    for _ in 0..n {
        r.read_exact(&mut b4)?;
        let len = u32::from_le_bytes(b4) as usize;
        if len == 0 || len > MAX_KEY_BYTES || len as u64 + 12 > bytes.len() as u64 - r.position() {
            return Err(invalid_state("Invalid content-cache path length"));
        }
        let mut s = vec![0; len];
        r.read_exact(&mut s)?;
        r.read_exact(&mut b4)?;
        let mtime = u32::from_le_bytes(b4);
        r.read_exact(&mut b8)?;
        let size = u64::from_le_bytes(b8);
        let key = String::from_utf8(s)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        if !valid_key(&key) {
            return Err(invalid_state("Invalid content-cache path"));
        }
        map.try_reserve(1).map_err(io::Error::other)?;
        if map.insert(key, Stamp { mtime, size }).is_some() {
            return Err(invalid_state("Duplicate content-cache state path"));
        }
    }
    if r.position() != bytes.len() as u64 {
        return Err(invalid_state(
            "Unexpected trailing content-cache state bytes",
        ));
    }
    Ok(map)
}

fn encode_state(state: &HashMap<String, Stamp>) -> io::Result<Vec<u8>> {
    let mut length = 16usize;
    for key in state.keys() {
        if !valid_key(key) {
            return Err(invalid_state("Invalid content-cache path"));
        }
        length = length
            .checked_add(16 + key.len())
            .ok_or_else(|| invalid_state("Content-cache state size overflow"))?;
        if length as u64 > MAX_STATE_BYTES {
            return Err(invalid_state("Content-cache state exceeds its write bound"));
        }
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(length).map_err(io::Error::other)?;
    bytes.extend_from_slice(STATE_MAGIC);
    bytes.extend_from_slice(&(state.len() as u64).to_le_bytes());
    for (key, stamp) in state {
        bytes.extend_from_slice(&(key.len() as u32).to_le_bytes());
        bytes.extend_from_slice(key.as_bytes());
        bytes.extend_from_slice(&stamp.mtime.to_le_bytes());
        bytes.extend_from_slice(&stamp.size.to_le_bytes());
    }
    Ok(bytes)
}

fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_KEY_BYTES && !key.contains('\0')
}

fn invalid_state(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{path::PathBuf, sync::atomic::AtomicU64, time::SystemTime};

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-content-store-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            if let Err(error) = fs::remove_dir_all(&self.0) {
                eprintln!("Couldn't clean owned content-store fixture: {error}");
            }
        }
    }

    #[test]
    fn unavailable_or_unrecognized_caches_are_not_recursively_reset() {
        for foreign_schema in [false, true] {
            let fixture = Fixture::new();
            let probe = fixture.0.join("foreign-probe.txt");
            fs::write(&probe, b"preserve this unrelated file").unwrap();
            let version = if foreign_schema { CACHE_VERSION } else { "999" };
            fs::write(fixture.0.join("version"), version).unwrap();
            if foreign_schema {
                let mut builder = Schema::builder();
                builder.add_text_field("foreign", TEXT);
                Index::create_in_dir(&fixture.0, builder.build()).unwrap();
            }
            assert!(
                Store::open(&fixture.0).is_err(),
                "An unsupported version/schema must not be deleted and reopened as empty"
            );
            assert_eq!(fs::read(&probe).unwrap(), b"preserve this unrelated file");
            assert_eq!(
                fs::read(fixture.0.join("version")).unwrap(),
                version.as_bytes()
            );
        }
        let fixture = Fixture::new();
        let probe = fixture.0.join("unrecognized.txt");
        fs::write(&probe, b"preserve missing-version input").unwrap();
        assert!(Store::open(&fixture.0).is_err());
        assert_eq!(fs::read(probe).unwrap(), b"preserve missing-version input");
    }

    #[test]
    fn corrupt_state_is_an_error_not_an_empty_successful_cache() {
        let fixture = Fixture::new();
        let mut store = Store::open(&fixture.0).unwrap();
        store
            .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
            .unwrap();
        store.commit().unwrap();
        store.close().unwrap();
        let probe = fixture.0.join("foreign-probe.txt");
        fs::write(&probe, b"preserve alongside explicit rebuild").unwrap();
        let state = fixture.0.join(STATE);
        fs::write(&state, b"corrupt cached stamps").unwrap();
        assert!(
            Store::open(&fixture.0).is_err(),
            "Malformed state must not be accepted as complete empty coverage"
        );
        assert_eq!(fs::read(&state).unwrap(), b"corrupt cached stamps");
        let mut rebuilt = Store::rebuild(&fixture.0).unwrap();
        assert!(rebuilt.state.is_empty());
        assert_eq!(rebuilt.reader().docs(), 0);
        rebuilt
            .put("repaired.txt", Stamp { mtime: 2, size: 6 }, Some("needle"))
            .unwrap();
        rebuilt.commit().unwrap();
        rebuilt.close().unwrap();
        let reopened = Store::open(&fixture.0).unwrap();
        assert_eq!(reopened.state.len(), 1);
        assert_eq!(
            reopened
                .reader()
                .search(&["needle".into()], None, 10, &AtomicBool::new(false))
                .unwrap(),
            ["repaired.txt"]
        );
        reopened.close().unwrap();
        assert_eq!(
            fs::read(probe).unwrap(),
            b"preserve alongside explicit rebuild"
        );
    }

    #[test]
    #[cfg(windows)]
    fn a_failed_state_publication_cannot_reopen_as_complete_obsolete_stamps() {
        for clear in [true, false] {
            let fixture = Fixture::new();
            let mut store = Store::open(&fixture.0).unwrap();
            store
                .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
                .unwrap();
            store.commit().unwrap();
            let state_path = fixture.0.join(STATE);
            let previous = fs::read(&state_path).unwrap();
            let lease = native_fs::open_snapshot(&state_path).unwrap();
            let result = if clear {
                store.clear()
            } else {
                store
                    .put("added.txt", Stamp { mtime: 2, size: 6 }, Some("needle"))
                    .unwrap();
                store.commit()
            };
            assert!(result.is_err());
            assert_eq!(store.reader().docs(), if clear { 0 } else { 2 });
            store.close().unwrap();
            drop(lease);
            assert_eq!(fs::read(&state_path).unwrap(), previous);
            let reopened = Store::open(&fixture.0);
            let error = match reopened {
                Err(error) => error.to_string(),
                Ok(store) => {
                    let observed = (store.state.len(), store.reader().docs());
                    store.close().unwrap();
                    panic!(
                        "A failed state publication accepted obsolete stamps/documents: {observed:?}"
                    );
                }
            };
            assert!(error.contains("committed"), "{error}");
            assert_eq!(fs::read(&state_path).unwrap(), previous);
            let rebuilt = Store::rebuild(&fixture.0).unwrap();
            assert!(rebuilt.state.is_empty());
            assert_eq!(rebuilt.reader().docs(), 0);
            rebuilt.close().unwrap();
            let reopened = Store::open(&fixture.0).unwrap();
            assert!(reopened.state.is_empty());
            assert_eq!(reopened.reader().docs(), 0);
            reopened.close().unwrap();
            fs::remove_file(&state_path).unwrap();
            assert!(
                Store::open(&fixture.0).is_err(),
                "A committed empty index cannot accept missing acknowledgment metadata"
            );
        }
    }

    #[test]
    fn malformed_state_lengths_duplicates_and_trailing_bytes_are_rejected() {
        let mut map = HashMap::new();
        map.insert("owned.txt".into(), Stamp { mtime: 1, size: 6 });
        let valid = encode_state(&map).unwrap();
        let mut count = valid.clone();
        count[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
        let mut length = valid.clone();
        length[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
        let mut duplicate = valid.clone();
        duplicate[8..16].copy_from_slice(&2u64.to_le_bytes());
        duplicate.extend_from_slice(&valid[16..]);
        let mut trailing = valid.clone();
        trailing.push(1);
        let mut nul = valid.clone();
        nul[20] = 0;
        let mut invalid_utf8 = valid.clone();
        invalid_utf8[20] = 0xff;
        for bytes in [count, length, duplicate, trailing, nul, invalid_utf8] {
            assert!(decode_state(&bytes).is_err());
        }
        assert_eq!(decode_state(&valid).unwrap(), map);
    }

    #[test]
    fn explicit_rebuild_cannot_displace_an_existing_writer() {
        let fixture = Fixture::new();
        let mut writer = Store::open(&fixture.0).unwrap();
        writer
            .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
            .unwrap();
        writer.commit().unwrap();
        let state = fs::read(fixture.0.join(STATE)).unwrap();
        assert!(Store::rebuild(&fixture.0).is_err());
        assert_eq!(fs::read(fixture.0.join(STATE)).unwrap(), state);
        assert_eq!(writer.reader().docs(), 1);
        writer.close().unwrap();
        let rebuilt = Store::rebuild(&fixture.0).unwrap();
        assert!(rebuilt.state.is_empty());
        assert_eq!(rebuilt.reader().docs(), 0);
        rebuilt.close().unwrap();
    }

    #[test]
    fn cache_commits_preserve_unowned_legacy_staging_names() {
        let fixture = Fixture::new();
        let mut store = Store::open(&fixture.0).unwrap();
        let probe = fixture.0.join("state.tmp");
        fs::write(&probe, b"unrelated staging collision").unwrap();
        store
            .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
            .unwrap();
        store.commit().unwrap();
        store.close().unwrap();
        assert_eq!(fs::read(probe).unwrap(), b"unrelated staging collision");
    }

    #[test]
    fn matching_documents_without_a_valid_stored_path_are_not_successful_partial_results() {
        for invalid_path in [None, Some(""), Some("invalid\0path.txt")] {
            let fixture = Fixture::new();
            let mut store = Store::open(&fixture.0).unwrap();
            store
                .put("owned.txt", Stamp { mtime: 1, size: 6 }, Some("needle"))
                .unwrap();
            let mut corrupt = tantivy::TantivyDocument::default();
            corrupt.add_text(store.body, "needle");
            if let Some(path) = invalid_path {
                corrupt.add_text(store.path, path);
            }
            store.writer().unwrap().add_document(corrupt).unwrap();
            store.commit().unwrap();
            let result =
                store
                    .reader()
                    .search(&["needle".into()], None, 10, &AtomicBool::new(false));
            store.close().unwrap();
            assert!(
                result.is_err(),
                "A matching document with path {invalid_path:?} was silently accepted: {result:?}"
            );
        }
    }

    #[test]
    fn indexes_searches_scopes_and_persists() {
        let fixture = Fixture::new();
        let dir = fixture.0.clone();
        let no = AtomicBool::new(false);
        let st = |m| Stamp { mtime: m, size: 1 };
        {
            let mut s = Store::open(&dir).unwrap();
            s.put(
                r"C:\Docs\Budget.docx",
                st(1),
                Some("The annual budget review, 2025"),
            )
            .unwrap();
            s.put(r"C:\Docs\sub\notes.txt", st(2), Some("budget draft notes"))
                .unwrap();
            s.put(r"D:\other.txt", st(3), Some("annual budget"))
                .unwrap();
            s.put(r"C:\Docs\image.pdf", st(4), None).unwrap();
            s.commit().unwrap();
            let r = s.reader();
            let mut all = r.search(&["budget".into()], None, 100, &no).unwrap();
            all.sort();
            assert_eq!(
                all,
                [
                    r"C:\Docs\Budget.docx",
                    r"C:\Docs\sub\notes.txt",
                    r"D:\other.txt"
                ]
            );
            let mut scoped = r
                .search(&["BUDGET".into()], Some(r"c:\docs"), 100, &no)
                .unwrap();
            scoped.sort();
            assert_eq!(scoped, [r"C:\Docs\Budget.docx", r"C:\Docs\sub\notes.txt"]);
            assert_eq!(
                r.search(&["annual budget".into()], None, 100, &no)
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                r.search(&["budget annual".into()], None, 100, &no)
                    .unwrap()
                    .len(),
                0
            );
            assert_eq!(
                r.search(&["budg*".into(), "draft".into()], None, 100, &no)
                    .unwrap(),
                [r"C:\Docs\sub\notes.txt"]
            );
            // Replacing and removing.
            s.put(r"C:\Docs\sub\notes.txt", st(5), Some("nothing here"))
                .unwrap();
            s.remove(r"d:\other.txt").unwrap();
            s.commit().unwrap();
            assert_eq!(
                r.search(&["budget".into()], None, 100, &no).unwrap(),
                [r"C:\Docs\Budget.docx"]
            );
            s.close().unwrap();
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.state.len(), 3);
        assert_eq!(s.state[r"c:\docs\sub\notes.txt"], st(5));
        assert_eq!(s.reader().docs(), 2);
        s.close().unwrap();
    }

    #[test]
    fn close_drains_committed_segments_and_releases_the_writer() {
        let fixture = Fixture::new();
        let dir = fixture.0.clone();
        let mut store = Store::open(&dir).unwrap();
        for n in 0..16 {
            store
                .put(
                    &format!(r"C:\Owned\{n}.txt"),
                    Stamp { mtime: n, size: 6 },
                    Some("needle"),
                )
                .unwrap();
            store
                .commit()
                .unwrap_or_else(|error| panic!("Commit {n} in {} failed: {error}", dir.display()));
        }
        let reader = store.reader();
        store.close().unwrap();
        let mut reopened = Store::open(&dir).unwrap();
        assert_eq!(reopened.state.len(), 16);
        reopened
            .put(
                r"C:\Owned\last.txt",
                Stamp { mtime: 17, size: 6 },
                Some("needle"),
            )
            .unwrap();
        reopened.commit().unwrap();
        assert_eq!(
            reopened
                .reader()
                .search(&["needle".into()], None, 100, &AtomicBool::new(false))
                .unwrap()
                .len(),
            17
        );
        reopened.close().unwrap();
        drop(reader);
    }

    fn find(store: &Store, word: &str) -> Vec<String> {
        store
            .reader()
            .search(&[word.to_owned()], None, 10, &AtomicBool::new(false))
            .unwrap()
    }

    #[test]
    fn a_second_store_reads_the_index_while_another_writes_and_takes_over_after() {
        let fixture = Fixture::new();
        let mut first = Store::open(&fixture.0).unwrap();
        assert_eq!(first.acquire().unwrap(), Access::Writer);
        first
            .put("one.txt", Stamp { mtime: 1, size: 3 }, Some("alpha"))
            .unwrap();
        first.commit().unwrap();

        let mut second = Store::open(&fixture.0).unwrap();
        assert_eq!(
            second.acquire().unwrap(),
            Access::ReadOnly { changed: false }
        );
        assert_eq!(find(&second, "alpha"), ["one.txt"]);

        first
            .put("two.txt", Stamp { mtime: 2, size: 4 }, Some("beta"))
            .unwrap();
        first.commit().unwrap();
        assert_eq!(
            second.acquire().unwrap(),
            Access::ReadOnly { changed: true }
        );
        assert_eq!(find(&second, "beta"), ["two.txt"]);
        assert_eq!(
            second.acquire().unwrap(),
            Access::ReadOnly { changed: false }
        );

        first.close().unwrap();
        assert_eq!(second.acquire().unwrap(), Access::Writer);
        // The state the first store committed is taken over, not lost or rebuilt.
        assert_eq!(second.state.len(), 2);
        second.remove("one.txt").unwrap();
        second.commit().unwrap();
        second.close().unwrap();

        let reopened = Store::open(&fixture.0).unwrap();
        assert_eq!(reopened.state.len(), 1);
        assert!(find(&reopened, "alpha").is_empty());
        assert_eq!(find(&reopened, "beta"), ["two.txt"]);
        reopened.close().unwrap();
    }

    #[test]
    fn a_writer_dropped_without_closing_leaves_the_lock_takeable() {
        let fixture = Fixture::new();
        let mut first = Store::open(&fixture.0).unwrap();
        first
            .put("one.txt", Stamp { mtime: 1, size: 3 }, Some("alpha"))
            .unwrap();
        first.commit().unwrap();
        let mut second = Store::open(&fixture.0).unwrap();
        assert!(matches!(second.acquire().unwrap(), Access::ReadOnly { .. }));
        drop(first);
        assert_eq!(second.acquire().unwrap(), Access::Writer);
        assert_eq!(find(&second, "alpha"), ["one.txt"]);
        second.close().unwrap();
    }
}
