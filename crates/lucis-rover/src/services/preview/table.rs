//! Streams delimited text (CSV and TSV) for Quick Look. Files are read in 64 KiB chunks through
//! one quote-aware state machine, so counting, page reads and raw pages agree on where each row
//! starts, even when a quoted cell spans several lines. Nothing loads the whole file.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

use lucis_rover_core::tasks::CancelToken;
use lucis_rover_ops::osfs;

pub(crate) const PAGE_SIZES: [usize; 3] = [20, 50, 100];
const CHUNK: usize = 64 * 1024;
/// Rows between remembered byte positions; doubles whenever the index is full.
const FIRST_INTERVAL: u64 = 1_000;
const MAX_CHECKPOINTS: usize = 65_536;
const MAX_COLUMNS: usize = 256;
/// Bytes kept per cell and per raw page; the rest is still read to find the row boundary.
const MAX_CELL: usize = 4 * 1024;
const MAX_RAW: usize = 2 * 1024 * 1024;
const SNIFF_ROWS: usize = 20;

pub(crate) fn supports(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv") || ext.eq_ignore_ascii_case("tsv"))
}

/// Size and modified time when the preview opened; every read checks them so positions
/// remembered from an earlier read are never applied to different contents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

#[derive(Clone, Debug)]
pub(crate) struct Table {
    path: PathBuf,
    pub(crate) delimiter: u8,
    /// Offset of the first row, after a UTF-8 byte-order mark.
    pub(crate) start: u64,
    stamp: Stamp,
}

pub(crate) struct Page {
    pub(crate) first: u64,
    pub(crate) rows: Vec<Vec<String>>,
    pub(crate) columns: usize,
    pub(crate) raw: String,
    pub(crate) raw_truncated: bool,
    /// Whether another row follows this page.
    pub(crate) more: bool,
    /// Byte offset where the row after this page starts, when known.
    pub(crate) next: Option<u64>,
}

pub(crate) struct Count {
    pub(crate) rows: u64,
    /// An unclosed quote reached the end of the file, so the last row absorbed the rest.
    pub(crate) approximate: bool,
    pub(crate) index: Index,
}

/// Byte offsets of every `interval`-th row: `offsets[i]` is where row `i * interval` starts.
#[derive(Clone, Debug)]
pub(crate) struct Index {
    pub(crate) interval: u64,
    pub(crate) offsets: Vec<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    FieldStart,
    Unquoted,
    Quoted,
    QuoteInQuoted,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Step {
    /// The current byte belongs to the current cell.
    Byte,
    Skip,
    FieldEnd,
    RowEnd,
    BlankLine,
}

/// RFC 4180 with common relaxations: quotes only open at the start of a cell, `""` inside quotes
/// is a literal quote, CR outside quotes is dropped and empty lines are not rows.
struct Machine {
    delimiter: u8,
    state: State,
    /// The current line has produced a row (any byte other than CR so far).
    content: bool,
}

impl Machine {
    fn new(delimiter: u8) -> Self {
        Self {
            delimiter,
            state: State::FieldStart,
            content: false,
        }
    }

    fn feed(&mut self, b: u8) -> Step {
        match self.state {
            State::Quoted => {
                if b == b'"' {
                    self.state = State::QuoteInQuoted;
                    Step::Skip
                } else {
                    Step::Byte
                }
            }
            State::QuoteInQuoted if b == b'"' => {
                self.state = State::Quoted;
                Step::Byte
            }
            State::QuoteInQuoted => {
                self.state = State::Unquoted;
                self.structural(b)
            }
            State::FieldStart | State::Unquoted => self.structural(b),
        }
    }

    fn structural(&mut self, b: u8) -> Step {
        match b {
            b'\n' => {
                let row = self.content;
                self.state = State::FieldStart;
                self.content = false;
                if row { Step::RowEnd } else { Step::BlankLine }
            }
            b'\r' => Step::Skip,
            _ => {
                self.content = true;
                if b == self.delimiter {
                    self.state = State::FieldStart;
                    Step::FieldEnd
                } else if b == b'"' && self.state == State::FieldStart {
                    self.state = State::Quoted;
                    Step::Skip
                } else {
                    self.state = State::Unquoted;
                    Step::Byte
                }
            }
        }
    }

    fn open_quote(&self) -> bool {
        self.state == State::Quoted
    }
}

fn changed() -> String {
    "The file changed while it was being previewed. Reopen Quick Look to see the current contents."
        .into()
}

impl Table {
    pub(crate) fn open(path: &Path) -> Result<Self, String> {
        let mut file = osfs::open(path).map_err(|e| format!("Couldn't open the file: {e}"))?;
        let stamp = stamp(&file)?;
        let mut sample = Vec::new();
        (&mut file)
            .take(CHUNK as u64)
            .read_to_end(&mut sample)
            .map_err(|e| format!("Couldn't read the file: {e}"))?;
        let start = if sample.starts_with(&[0xEF, 0xBB, 0xBF]) {
            3
        } else {
            0
        };
        let tsv = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("tsv"));
        let delimiter = if tsv {
            b'\t'
        } else {
            sniff(&sample[start as usize..])
        };
        Ok(Self {
            path: path.to_path_buf(),
            delimiter,
            start,
            stamp,
        })
    }

    pub(crate) fn delimiter_name(&self) -> &'static str {
        match self.delimiter {
            b'\t' => "Tab",
            b';' => "Semicolon",
            _ => "Comma",
        }
    }

    fn file(&self, at: u64) -> Result<File, String> {
        let mut file =
            osfs::open(&self.path).map_err(|e| format!("Couldn't open the file: {e}"))?;
        if stamp(&file)? != self.stamp {
            return Err(changed());
        }
        file.seek(SeekFrom::Start(at))
            .map_err(|e| format!("Couldn't read the file: {e}"))?;
        Ok(file)
    }

    /// Counts rows and records the jump index, publishing progress after every chunk.
    pub(crate) fn count(
        &self,
        cancel: &CancelToken,
        progress: &AtomicU64,
    ) -> Result<Count, String> {
        let file = self.file(self.start)?;
        let count = count_rows(
            file,
            self.delimiter,
            self.start,
            CHUNK,
            FIRST_INTERVAL,
            MAX_CHECKPOINTS,
            cancel,
            progress,
        )?;
        if self.file(0).is_err() {
            return Err(changed());
        }
        Ok(count)
    }

    /// Reads rows `first..first + size`, starting from a known row position at or before them.
    pub(crate) fn page(
        &self,
        from: (u64, u64),
        first: u64,
        size: usize,
        cancel: &CancelToken,
    ) -> Result<Page, String> {
        let file = self.file(from.1)?;
        read_page(file, self.delimiter, from, first, size, CHUNK, cancel)
    }
}

fn stamp(file: &File) -> Result<Stamp, String> {
    let metadata = file
        .metadata()
        .map_err(|e| format!("Couldn't inspect the file: {e}"))?;
    if !metadata.is_file() {
        return Err("Only regular files can be previewed as a table.".into());
    }
    Ok(Stamp {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// Picks comma or semicolon by which separates more cells in the first rows.
fn sniff(sample: &[u8]) -> u8 {
    let cells = |delimiter| {
        let mut machine = Machine::new(delimiter);
        let (mut fields, mut rows) = (0, 0);
        for &b in sample {
            match machine.feed(b) {
                Step::FieldEnd => fields += 1,
                Step::RowEnd => {
                    rows += 1;
                    if rows == SNIFF_ROWS {
                        break;
                    }
                }
                _ => {}
            }
        }
        fields
    };
    if cells(b';') > cells(b',') {
        b';'
    } else {
        b','
    }
}

#[allow(clippy::too_many_arguments)]
fn count_rows(
    mut file: impl Read,
    delimiter: u8,
    start: u64,
    chunk: usize,
    interval: u64,
    max_checkpoints: usize,
    cancel: &CancelToken,
    progress: &AtomicU64,
) -> Result<Count, String> {
    let mut machine = Machine::new(delimiter);
    let mut buffer = vec![0; chunk];
    let mut index = Index {
        interval,
        offsets: vec![start],
    };
    let (mut rows, mut offset) = (0u64, start);
    loop {
        if cancel.is_cancelled() {
            return Err("Counting cancelled.".into());
        }
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Couldn't read the file: {e}")),
        };
        for (i, &b) in buffer[..read].iter().enumerate() {
            if machine.feed(b) == Step::RowEnd {
                rows += 1;
                if rows.is_multiple_of(index.interval) {
                    index.offsets.push(offset + i as u64 + 1);
                    if index.offsets.len() == max_checkpoints {
                        let mut keep = 0;
                        index.offsets.retain(|_| {
                            keep += 1;
                            keep % 2 == 1
                        });
                        index.interval *= 2;
                    }
                }
            }
        }
        offset += read as u64;
        progress.store(rows, Ordering::Relaxed);
    }
    let approximate = machine.open_quote();
    if machine.content {
        rows += 1;
    }
    progress.store(rows, Ordering::Relaxed);
    Ok(Count {
        rows,
        approximate,
        index,
    })
}

fn read_page(
    mut file: impl Read,
    delimiter: u8,
    (mut row, mut offset): (u64, u64),
    first: u64,
    size: usize,
    chunk: usize,
    cancel: &CancelToken,
) -> Result<Page, String> {
    let mut machine = Machine::new(delimiter);
    let mut buffer = vec![0; chunk];
    let mut rows: Vec<Vec<String>> = Vec::with_capacity(size);
    let (mut cells, mut cell, mut cell_truncated) = (Vec::new(), Vec::new(), false);
    let (mut raw, mut raw_truncated, mut started) = (Vec::new(), false, false);
    let mut next = None;
    let take = |cell: &mut Vec<u8>, truncated: &mut bool| {
        let mut text = String::from_utf8_lossy(cell).into_owned();
        if std::mem::take(truncated) {
            text.push('…');
        }
        cell.clear();
        text
    };
    loop {
        if cancel.is_cancelled() {
            return Err("Page read cancelled.".into());
        }
        let read = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("Couldn't read the file: {e}")),
        };
        for (i, &b) in buffer[..read].iter().enumerate() {
            let step = machine.feed(b);
            if row < first {
                if step == Step::RowEnd {
                    row += 1;
                }
                continue;
            }
            if rows.len() == size {
                // Probing: any byte that starts a row means another page exists.
                if machine.content {
                    return Ok(page(first, rows, raw, raw_truncated, true, next));
                }
                continue;
            }
            // Raw text starts at the page's first row and keeps every byte up to its last row.
            started |= machine.content;
            if started {
                if raw.len() < MAX_RAW {
                    raw.push(b);
                } else {
                    raw_truncated = true;
                }
            }
            match step {
                Step::Byte => {
                    if cell.len() < MAX_CELL {
                        cell.push(b);
                    } else {
                        cell_truncated = true;
                    }
                }
                Step::FieldEnd => {
                    let text = take(&mut cell, &mut cell_truncated);
                    if cells.len() < MAX_COLUMNS {
                        cells.push(text);
                    }
                }
                Step::RowEnd => {
                    let text = take(&mut cell, &mut cell_truncated);
                    if cells.len() < MAX_COLUMNS {
                        cells.push(text);
                    }
                    rows.push(std::mem::take(&mut cells));
                    row += 1;
                    if rows.len() == size {
                        next = Some(offset + i as u64 + 1);
                    }
                }
                Step::Skip | Step::BlankLine => {}
            }
        }
        offset += read as u64;
    }
    if row >= first && rows.len() < size && machine.content {
        let text = take(&mut cell, &mut cell_truncated);
        if cells.len() < MAX_COLUMNS {
            cells.push(text);
        }
        rows.push(cells);
    }
    Ok(page(first, rows, raw, raw_truncated, false, next))
}

fn page(
    first: u64,
    rows: Vec<Vec<String>>,
    raw: Vec<u8>,
    raw_truncated: bool,
    more: bool,
    next: Option<u64>,
) -> Page {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut raw = String::from_utf8_lossy(&raw).into_owned();
    if raw.ends_with('\n') {
        raw.pop();
        if raw.ends_with('\r') {
            raw.pop();
        }
    }
    Page {
        first,
        rows,
        columns,
        raw,
        raw_truncated,
        more,
        next: next.filter(|_| more),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRICKY: &str =
        "id,note\r\n1,\"multi\nline, with comma\"\r\n\r\n2,\"say \"\"hi\"\"\"\n3,plain\n4,last";

    fn count(text: &str, chunk: usize, interval: u64, max: usize) -> Count {
        count_rows(
            text.as_bytes(),
            b',',
            0,
            chunk,
            interval,
            max,
            &CancelToken::default(),
            &AtomicU64::new(0),
        )
        .unwrap()
    }

    fn page_at(text: &str, from: (u64, u64), first: u64, size: usize, chunk: usize) -> Page {
        let bytes = &text.as_bytes()[from.1 as usize..];
        read_page(
            bytes,
            b',',
            from,
            first,
            size,
            chunk,
            &CancelToken::default(),
        )
        .unwrap()
    }

    #[test]
    fn counts_rows_not_lines_across_every_chunk_boundary() {
        for chunk in [1, 2, 3, 7, CHUNK] {
            let counted = count(TRICKY, chunk, 1_000, 16);
            assert_eq!(counted.rows, 5, "chunk {chunk}");
            assert!(!counted.approximate);
        }
        let open = count("a,b\n1,\"never closed\n2,3\n", 4, 1_000, 16);
        assert_eq!(open.rows, 2);
        assert!(open.approximate);
        assert_eq!(count("", 4, 1_000, 16).rows, 0);
        assert_eq!(count("\r\n\n", 4, 1_000, 16).rows, 0);
    }

    #[test]
    fn pages_parse_quoted_cells_and_raw_text_matches_the_rows() {
        for chunk in [1, 3, CHUNK] {
            let page = page_at(TRICKY, (0, 0), 1, 2, chunk);
            assert_eq!(
                page.rows,
                [
                    vec!["1".to_owned(), "multi\nline, with comma".into()],
                    vec!["2".into(), "say \"hi\"".into()],
                ],
                "chunk {chunk}"
            );
            assert_eq!(
                page.raw,
                "1,\"multi\nline, with comma\"\r\n\r\n2,\"say \"\"hi\"\"\""
            );
            assert!(page.more && page.columns == 2);
            let next = page.next.unwrap();
            let rest = page_at(TRICKY, (3, next), 3, 2, chunk);
            assert_eq!(
                rest.rows,
                [
                    vec!["3".to_owned(), "plain".into()],
                    vec!["4".into(), "last".into()]
                ]
            );
            assert!(!rest.more && rest.next.is_none());
        }
    }

    #[test]
    fn a_compacted_jump_index_lands_on_the_same_rows_as_a_sequential_read() {
        let text: String = (0..40).map(|n| format!("{n},\"cell\n{n}\"\n")).collect();
        let counted = count(&text, 5, 2, 4);
        assert_eq!(counted.rows, 40);
        assert!(counted.index.offsets.len() < 4 && counted.index.interval > 2);
        for (i, &offset) in counted.index.offsets.iter().enumerate() {
            let row = i as u64 * counted.index.interval;
            let jumped = page_at(&text, (row, offset), row, 1, 5);
            let walked = page_at(&text, (0, 0), row, 1, 5);
            assert_eq!(jumped.rows, walked.rows);
            assert_eq!(jumped.rows[0][0], row.to_string());
        }
    }

    #[test]
    fn detects_semicolons_and_skips_a_byte_order_mark() {
        assert_eq!(sniff(b"a;b;c\n\"1,5\";2;3\n"), b';');
        assert_eq!(sniff(b"a,b\n\"x;y\",2\n"), b',');
        let dir = std::env::temp_dir().join(format!(
            "lucis-table-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("data.tsv");
        std::fs::write(&path, b"\xEF\xBB\xBFa\tb\n1\t2\n").unwrap();
        let table = Table::open(&path).unwrap();
        assert_eq!((table.delimiter, table.start), (b'\t', 3));
        let first = table
            .page((0, table.start), 0, 20, &CancelToken::default())
            .unwrap();
        assert_eq!(first.rows[0], ["a", "b"]);
        let counted = table
            .count(&CancelToken::default(), &AtomicU64::new(0))
            .unwrap();
        assert_eq!(counted.rows, 2);
        std::fs::write(&path, b"changed\n").unwrap();
        assert!(table.page((0, 3), 0, 20, &CancelToken::default()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
