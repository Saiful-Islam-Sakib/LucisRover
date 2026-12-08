//! The full-text index: one tantivy document per file (lower-cased path key, body text), plus a
//! small state file of what's indexed (path → modified time and size) so the indexer can tell
//! new, changed and deleted files apart without opening the index.

use std::{
    collections::HashMap,
    fs,
    io::{self, BufReader, BufWriter, Read, Write},
    ops::Bound,
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use tantivy::{
    Index, IndexReader, IndexWriter, ReloadPolicy, SegmentReader, Term,
    collector::{Collector, SegmentCollector},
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
    dir: PathBuf,
    index: Index,
    reader: IndexReader,
    writer: Option<IndexWriter>,
    key: Field,
    path: Field,
    body: Field,
    /// Lower-cased path → stamp, as of the last commit (plus pending changes).
    pub state: HashMap<String, Stamp>,
    pending: usize,
}

const STATE: &str = "state.bin";
const STATE_MAGIC: &[u8; 8] = b"MPCSTAT1";
/// Bump when the schema or extraction changes so old indexes are rebuilt.
const VERSION: &str = "1";

fn schema() -> (Schema, Field, Field, Field) {
    let mut b = Schema::builder();
    let key = b.add_text_field("key", STRING);
    let path = b.add_text_field("path", STORED);
    let body = b.add_text_field("body", TEXT);
    (b.build(), key, path, body)
}

impl Store {
    /// Opens (or creates) the index in `dir`. A damaged or outdated index is wiped and rebuilt.
    pub fn open(dir: &Path) -> io::Result<Store> {
        match Self::try_open(dir) {
            Ok(s) => Ok(s),
            Err(_) => {
                let _ = fs::remove_dir_all(dir);
                Self::try_open(dir).map_err(io::Error::other)
            }
        }
    }

    fn try_open(dir: &Path) -> Result<Store, String> {
        let version = dir.join("version");
        if dir.exists() && fs::read_to_string(&version).ok().as_deref() != Some(VERSION) {
            return Err("outdated".into());
        }
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        fs::write(&version, VERSION).map_err(|e| e.to_string())?;
        let (schema, key, path, body) = schema();
        let mdir = directory::CacheDirectory::open(dir).map_err(|e| e.to_string())?;
        let index = Index::open_or_create(mdir, schema).map_err(|e| e.to_string())?;
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()
            .map_err(|e: tantivy::TantivyError| e.to_string())?;
        let state = read_state(&dir.join(STATE)).unwrap_or_default();
        Ok(Store {
            dir: dir.to_owned(),
            index,
            reader,
            writer: None,
            key,
            path,
            body,
            state,
            pending: 0,
        })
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
        let k = path.to_lowercase();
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
        if let Some(w) = self.writer.as_mut() {
            w.commit().map_err(io::Error::other)?;
        }
        self.reader.reload().map_err(io::Error::other)?;
        write_state(&self.dir.join(STATE), &self.state)?;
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
    store: Option<StoreReader>,
    path: Field,
    limit: usize,
    out: Vec<String>,
}

impl Collector for Paths {
    type Fruit = Vec<String>;
    type Child = SegPaths;

    fn for_segment(&self, _: u32, seg: &SegmentReader) -> tantivy::Result<SegPaths> {
        Ok(SegPaths {
            store: Some(seg.get_store_reader(16)?),
            path: self.path,
            limit: self.limit,
            out: Vec::new(),
        })
    }

    fn requires_scoring(&self) -> bool {
        false
    }

    fn merge_fruits(&self, fruits: Vec<Vec<String>>) -> tantivy::Result<Vec<String>> {
        let mut all: Vec<String> = fruits.into_iter().flatten().collect();
        all.truncate(self.limit);
        Ok(all)
    }
}

impl SegmentCollector for SegPaths {
    type Fruit = Vec<String>;

    fn collect(&mut self, doc: u32, _score: f32) {
        if self.out.len() >= self.limit {
            return;
        }
        let Some(store) = &self.store else { return };
        if let Ok(d) = store.get::<tantivy::TantivyDocument>(doc)
            && let Some(p) = d.get_first(self.path).and_then(|v| v.as_str())
        {
            self.out.push(p.to_owned());
        }
    }

    fn harvest(self) -> Vec<String> {
        self.out
    }
}

fn read_state(path: &Path) -> io::Result<HashMap<String, Stamp>> {
    let mut r = BufReader::new(fs::File::open(path)?);
    let mut magic = [0; 8];
    r.read_exact(&mut magic)?;
    if &magic != STATE_MAGIC {
        return Err(io::Error::other("bad state file"));
    }
    let mut b4 = [0; 4];
    let mut b8 = [0; 8];
    r.read_exact(&mut b8)?;
    let n = u64::from_le_bytes(b8) as usize;
    let mut map = HashMap::with_capacity(n.min(10_000_000));
    for _ in 0..n {
        r.read_exact(&mut b4)?;
        let len = u32::from_le_bytes(b4) as usize;
        let mut s = vec![0; len];
        r.read_exact(&mut s)?;
        r.read_exact(&mut b4)?;
        let mtime = u32::from_le_bytes(b4);
        r.read_exact(&mut b8)?;
        let size = u64::from_le_bytes(b8);
        map.insert(
            String::from_utf8(s).map_err(io::Error::other)?,
            Stamp { mtime, size },
        );
    }
    Ok(map)
}

fn write_state(path: &Path, state: &HashMap<String, Stamp>) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut w = BufWriter::new(fs::File::create(&tmp)?);
        w.write_all(STATE_MAGIC)?;
        w.write_all(&(state.len() as u64).to_le_bytes())?;
        for (k, s) in state {
            w.write_all(&(k.len() as u32).to_le_bytes())?;
            w.write_all(k.as_bytes())?;
            w.write_all(&s.mtime.to_le_bytes())?;
            w.write_all(&s.size.to_le_bytes())?;
        }
        w.flush()?;
    }
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "mp-content-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn indexes_searches_scopes_and_persists() {
        let dir = temp();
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
        }
        let s = Store::open(&dir).unwrap();
        assert_eq!(s.state.len(), 3);
        assert_eq!(s.state[r"c:\docs\sub\notes.txt"], st(5));
        assert_eq!(s.reader().docs(), 2);
        drop(s);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn close_drains_committed_segments_and_releases_the_writer() {
        let dir = temp();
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
        fs::remove_dir_all(&dir).unwrap();
    }
}
