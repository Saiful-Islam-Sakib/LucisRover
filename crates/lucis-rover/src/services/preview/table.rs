//! Streams delimited text (CSV and TSV) for Quick Look. Files are read in 64 KiB chunks through
//! one quote-aware state machine, so counting, page reads and raw pages agree on where each row
//! starts, even when a quoted cell spans several lines. Nothing loads the whole file.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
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
/// Bytes kept per cell; the rest is still read to find the row boundary.
const MAX_CELL: usize = 4 * 1024;
/// Raw text kept per page; a longer page is cut after its last complete row.
pub(crate) const MAX_RAW: usize = 2 * 1024 * 1024;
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
    /// The page's exact text, without the final line break.
    pub(crate) raw: String,
    /// `raw` split into lines; each line that starts a row carries that row's number.
    pub(crate) lines: Vec<(Option<u64>, String)>,
    /// Rows contained in `raw`; fewer than `rows` when the page was over [`MAX_RAW`].
    pub(crate) raw_rows: usize,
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
}

/// Shared between the counting task and the viewer: the rows counted so far and the byte
/// offsets of every `interval`-th row, so pages already scanned can be opened directly.
pub(crate) struct Progress {
    rows: AtomicU64,
    index: Mutex<Index>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Index {
    interval: u64,
    /// `offsets[i]` is where row `i * interval` starts.
    offsets: Vec<u64>,
}

impl Default for Progress {
    fn default() -> Self {
        Self {
            rows: AtomicU64::new(0),
            index: Mutex::new(Index {
                interval: FIRST_INTERVAL,
                offsets: Vec::new(),
            }),
        }
    }
}

impl Progress {
    /// Complete rows counted so far.
    pub(crate) fn rows(&self) -> u64 {
        self.rows.load(Ordering::Relaxed)
    }

    /// The indexed row start closest to `row` without passing it.
    pub(crate) fn position(&self, row: u64) -> Option<(u64, u64)> {
        let index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        let i = usize::try_from(row / index.interval)
            .unwrap_or(usize::MAX)
            .min(index.offsets.len().checked_sub(1)?);
        Some((i as u64 * index.interval, index.offsets[i]))
    }

    /// Called by the counter for rows on the current interval; returns the next interval.
    fn record(&self, row: u64, offset: u64, max: usize) -> u64 {
        let mut index = self.index.lock().unwrap_or_else(PoisonError::into_inner);
        if !row.is_multiple_of(index.interval) {
            return index.interval;
        }
        index.offsets.push(offset);
        if index.offsets.len() >= max {
            let mut keep = 0;
            index.offsets.retain(|_| {
                keep += 1;
                keep % 2 == 1
            });
            index.interval *= 2;
        }
        index.interval
    }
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

    /// Same transitions as feeding `buf[from..]` byte by byte, but jumps between quotes and
    /// line breaks with `memchr`. Returns the index of the line break that ends the next row,
    /// or `None` once the buffer is used up.
    fn next_row_end(&mut self, buf: &[u8], mut i: usize) -> Option<usize> {
        while i < buf.len() {
            match self.state {
                State::Quoted => {
                    i += memchr::memchr(b'"', &buf[i..])? + 1;
                    self.state = State::QuoteInQuoted;
                }
                State::QuoteInQuoted => {
                    if self.feed(buf[i]) == Step::RowEnd {
                        return Some(i);
                    }
                    i += 1;
                }
                State::FieldStart | State::Unquoted => {
                    let rest = &buf[i..];
                    let j = memchr::memchr2(b'\n', b'"', rest).unwrap_or(rest.len());
                    // Skipped bytes are delimiters, CRs and plain cell bytes: only the last one
                    // that isn't CR decides whether a following quote starts a cell.
                    if let Some(&last) = rest[..j].iter().rev().find(|&&b| b != b'\r') {
                        self.content = true;
                        self.state = if last == self.delimiter {
                            State::FieldStart
                        } else {
                            State::Unquoted
                        };
                    }
                    i += j;
                    if i < buf.len() {
                        if self.feed(buf[i]) == Step::RowEnd {
                            return Some(i);
                        }
                        i += 1;
                    }
                }
            }
        }
        None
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

    /// Counts rows, publishing the count and jump index after every chunk.
    pub(crate) fn count(&self, cancel: &CancelToken, progress: &Progress) -> Result<Count, String> {
        let file = self.file(self.start)?;
        let count = count_rows(
            file,
            self.delimiter,
            self.start,
            CHUNK,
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

fn read_chunk(file: &mut impl Read, buffer: &mut [u8]) -> Result<usize, String> {
    loop {
        match file.read(buffer) {
            Ok(read) => return Ok(read),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(format!("Couldn't read the file: {e}")),
        }
    }
}

fn count_rows(
    mut file: impl Read,
    delimiter: u8,
    start: u64,
    chunk: usize,
    max_checkpoints: usize,
    cancel: &CancelToken,
    progress: &Progress,
) -> Result<Count, String> {
    let mut machine = Machine::new(delimiter);
    let mut buffer = vec![0; chunk];
    let mut interval = progress.record(0, start, max_checkpoints);
    let (mut rows, mut offset) = (0u64, start);
    loop {
        if cancel.is_cancelled() {
            return Err("Counting cancelled.".into());
        }
        let read = read_chunk(&mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        let mut i = 0;
        while let Some(end) = machine.next_row_end(&buffer[..read], i) {
            rows += 1;
            if rows.is_multiple_of(interval) {
                interval = progress.record(rows, offset + end as u64 + 1, max_checkpoints);
            }
            i = end + 1;
        }
        offset += read as u64;
        progress.rows.store(rows, Ordering::Relaxed);
    }
    let approximate = machine.open_quote();
    if machine.content {
        rows += 1;
    }
    progress.rows.store(rows, Ordering::Relaxed);
    Ok(Count { rows, approximate })
}

/// The page's text so far, and where it can be cut after a complete row.
#[derive(Default)]
struct Raw {
    bytes: Vec<u8>,
    /// Offsets in `bytes` where each row starts.
    starts: Vec<usize>,
    in_row: bool,
    /// `bytes` length and row count after the last row that fit completely.
    complete: (usize, usize),
    truncated: bool,
}

impl Raw {
    fn push(&mut self, b: u8, content: bool, step: Step) {
        if self.truncated || (!content && self.bytes.is_empty()) {
            return;
        }
        if self.bytes.len() == MAX_RAW {
            self.truncated = true;
            return;
        }
        if content && !self.in_row {
            self.in_row = true;
            self.starts.push(self.bytes.len());
        }
        self.bytes.push(b);
        if step == Step::RowEnd {
            self.in_row = false;
            self.complete = (self.bytes.len(), self.starts.len());
        }
    }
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
    let mut raw = Raw::default();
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
        let read = read_chunk(&mut file, &mut buffer)?;
        if read == 0 {
            break;
        }
        let mut i = 0;
        while row < first {
            match machine.next_row_end(&buffer[..read], i) {
                Some(end) => {
                    row += 1;
                    i = end + 1;
                }
                None => i = read,
            }
            if i == read {
                break;
            }
        }
        for (i, &b) in buffer[..read].iter().enumerate().skip(i) {
            let step = machine.feed(b);
            if rows.len() == size {
                // Probing: any byte that starts a row means another page exists.
                if machine.content {
                    return Ok(page(first, rows, raw, true, next));
                }
                continue;
            }
            raw.push(b, machine.content, step);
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
        if !raw.truncated {
            raw.complete = (raw.bytes.len(), raw.starts.len());
        }
    }
    Ok(page(first, rows, raw, false, next))
}

fn page(first: u64, rows: Vec<Vec<String>>, mut raw: Raw, more: bool, next: Option<u64>) -> Page {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    if raw.truncated {
        if raw.complete.0 > 0 {
            raw.bytes.truncate(raw.complete.0);
            raw.starts.truncate(raw.complete.1);
        } else if let Err(e) = std::str::from_utf8(&raw.bytes)
            && e.error_len().is_none()
        {
            // A single row over the limit: keep what fits without splitting a character.
            raw.bytes.truncate(e.valid_up_to());
        }
    }
    while raw.bytes.last().is_some_and(|b| matches!(b, b'\n' | b'\r')) {
        raw.bytes.pop();
    }
    let mut lines = Vec::new();
    let mut starts = raw.starts.iter().zip(first + 1..).peekable();
    let mut at = 0;
    for line in raw.bytes.split(|&b| b == b'\n') {
        let end = at + line.len();
        let number = starts.next_if(|(start, _)| **start < end).map(|(_, n)| n);
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        lines.push((number, String::from_utf8_lossy(line).into_owned()));
        at = end + 1;
    }
    Page {
        first,
        raw_rows: if raw.truncated {
            raw.starts.len()
        } else {
            rows.len()
        },
        rows,
        columns,
        raw: String::from_utf8_lossy(&raw.bytes).into_owned(),
        lines,
        raw_truncated: raw.truncated,
        more,
        next: next.filter(|_| more),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TRICKY: &str =
        "id,note\r\n1,\"multi\nline, with comma\"\r\n\r\n2,\"say \"\"hi\"\"\"\n3,plain\n4,last";

    fn count_with(
        text: &[u8],
        delimiter: u8,
        chunk: usize,
        interval: u64,
        max: usize,
    ) -> (Count, Index) {
        let progress = Progress::default();
        progress.index.lock().unwrap().interval = interval;
        let count = count_rows(
            text,
            delimiter,
            0,
            chunk,
            max,
            &CancelToken::default(),
            &progress,
        )
        .unwrap();
        (count, progress.index.into_inner().unwrap())
    }

    fn count(text: &str, chunk: usize) -> Count {
        count_with(
            text.as_bytes(),
            b',',
            chunk,
            FIRST_INTERVAL,
            MAX_CHECKPOINTS,
        )
        .0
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

    /// Byte-by-byte reference: every row's cells and the offset after its line break.
    fn reference(text: &[u8], delimiter: u8) -> (Vec<(Vec<String>, usize)>, bool) {
        let mut machine = Machine::new(delimiter);
        let (mut rows, mut cells, mut cell) = (Vec::new(), Vec::new(), Vec::new());
        for (i, &b) in text.iter().enumerate() {
            match machine.feed(b) {
                Step::Byte => cell.push(b),
                Step::FieldEnd => {
                    cells.push(String::from_utf8_lossy(&std::mem::take(&mut cell)).into_owned())
                }
                Step::RowEnd => {
                    cells.push(String::from_utf8_lossy(&std::mem::take(&mut cell)).into_owned());
                    rows.push((std::mem::take(&mut cells), i + 1));
                }
                Step::Skip | Step::BlankLine => {}
            }
        }
        if machine.content {
            cells.push(String::from_utf8_lossy(&cell).into_owned());
            rows.push((cells, text.len()));
        }
        (rows, machine.open_quote())
    }

    /// Deterministic noise over the bytes that matter to the parser.
    fn noise(seed: u64, len: usize) -> Vec<u8> {
        const ALPHABET: &[u8] = b"ab,;\t\"\"\r\n\n";
        let mut state = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ALPHABET[(state >> 33) as usize % ALPHABET.len()]
            })
            .collect()
    }

    #[test]
    fn counts_rows_not_lines_across_every_chunk_boundary() {
        for chunk in [1, 2, 3, 7, CHUNK] {
            let counted = count(TRICKY, chunk);
            assert_eq!(counted.rows, 5, "chunk {chunk}");
            assert!(!counted.approximate);
        }
        let open = count("a,b\n1,\"never closed\n2,3\n", 4);
        assert_eq!(open.rows, 2);
        assert!(open.approximate);
        assert_eq!(count("", 4).rows, 0);
        assert_eq!(count("\r\n\n", 4).rows, 0);
        assert_eq!(
            count("a,\r\"b\nc\"\n", 3).rows,
            1,
            "a quote after CR still opens a cell"
        );
        assert_eq!(
            count("a\"b\nc\n", 3).rows,
            2,
            "a quote inside a cell is literal"
        );
    }

    #[test]
    fn the_fast_scanner_matches_the_byte_by_byte_machine_on_random_input() {
        for seed in 0..400 {
            let text = noise(seed, 1 + (seed as usize * 37) % 900);
            for delimiter in *b",;\t" {
                let (expected, open) = reference(&text, delimiter);
                for chunk in [1, 2, 5, 64, CHUNK] {
                    let (counted, index) = count_with(&text, delimiter, chunk, 2, 4);
                    assert_eq!(
                        counted.rows as usize,
                        expected.len(),
                        "seed {seed} chunk {chunk}"
                    );
                    assert_eq!(counted.approximate, open, "seed {seed}");
                    for (i, offset) in index.offsets.iter().enumerate().skip(1) {
                        let row = i * index.interval as usize;
                        assert_eq!(
                            *offset as usize,
                            expected[row - 1].1,
                            "seed {seed} row {row}"
                        );
                    }
                }
                for first in [0, 1, expected.len() / 2, expected.len().saturating_sub(1)] {
                    let page = read_page(
                        &text[..],
                        delimiter,
                        (0, 0),
                        first as u64,
                        3,
                        7,
                        &CancelToken::default(),
                    )
                    .unwrap();
                    let want: Vec<_> = expected
                        .iter()
                        .skip(first)
                        .take(3)
                        .map(|(cells, _)| cells.clone())
                        .collect();
                    assert_eq!(page.rows, want, "seed {seed} first {first}");
                    assert_eq!(page.more, expected.len() > first + 3);
                }
            }
        }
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
            assert_eq!(
                page.lines,
                [
                    (Some(2), "1,\"multi".to_owned()),
                    (None, "line, with comma\"".into()),
                    (None, String::new()),
                    (Some(3), "2,\"say \"\"hi\"\"\"".into()),
                ]
            );
            assert!(page.more && page.columns == 2 && !page.raw_truncated && page.raw_rows == 2);
            let next = page.next.unwrap();
            let rest = page_at(TRICKY, (3, next), 3, 2, chunk);
            assert_eq!(
                rest.rows,
                [
                    vec!["3".to_owned(), "plain".into()],
                    vec!["4".into(), "last".into()]
                ]
            );
            assert_eq!(
                rest.lines,
                [(Some(4), "3,plain".to_owned()), (Some(5), "4,last".into())]
            );
            assert!(!rest.more && rest.next.is_none());
        }
    }

    #[test]
    fn oversized_raw_pages_end_after_the_last_complete_row() {
        let row = format!("{}\n", "x".repeat(MAX_RAW / 3));
        let text = row.repeat(4);
        let page = page_at(&text, (0, 0), 0, 4, CHUNK);
        assert_eq!(page.rows.len(), 4);
        assert!(page.raw_truncated);
        assert_eq!(page.raw_rows, 2);
        assert_eq!(page.raw, row.repeat(2).trim_end());
        assert_eq!(page.lines.len(), 2);

        // One row alone over the limit keeps what fits, without splitting a character.
        let wide = format!("a{}\n", "é".repeat(MAX_RAW));
        let page = page_at(&wide, (0, 0), 0, 1, CHUNK);
        assert!(page.raw_truncated && page.raw_rows == 1);
        assert_eq!(page.raw.len(), MAX_RAW - 1);
        assert!(page.raw[1..].chars().all(|c| c == 'é'));
        assert!(page.rows[0][0].ends_with('…'));
    }

    #[test]
    fn a_compacted_index_published_during_the_count_lands_on_the_right_rows() {
        let text: String = (0..40).map(|n| format!("{n},\"cell\n{n}\"\n")).collect();
        let progress = Progress::default();
        *progress.index.lock().unwrap() = Index {
            interval: 2,
            offsets: Vec::new(),
        };
        let counted = count_rows(
            text.as_bytes(),
            b',',
            0,
            5,
            4,
            &CancelToken::default(),
            &progress,
        )
        .unwrap();
        assert_eq!((counted.rows, progress.rows()), (40, 40));
        let index = progress.index.lock().unwrap().clone();
        assert!(index.offsets.len() < 4 && index.interval > 2);
        for wanted in [0, 1, 7, 16, 33, 39] {
            let (row, offset) = progress.position(wanted).unwrap();
            assert!(row <= wanted);
            let jumped = page_at(&text, (row, offset), wanted, 1, 5);
            assert_eq!(jumped.rows[0][0], wanted.to_string());
        }
        assert!(Progress::default().position(5).is_none());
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
            .count(&CancelToken::default(), &Progress::default())
            .unwrap();
        assert_eq!(counted.rows, 2);
        std::fs::write(&path, b"changed\n").unwrap();
        assert!(table.page((0, 3), 0, 20, &CancelToken::default()).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// `cargo test --release -p lucis-rover --bin LucisRover table_count_speed -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark"]
    fn table_count_speed() {
        let mut text = Vec::new();
        let mut n = 0u64;
        while text.len() < 256 * 1024 * 1024 {
            n += 1;
            let note = match n % 100 {
                0 => "\"first line\nsecond line\"",
                37 => "\"has, a comma and \"\"quotes\"\"\"",
                _ => "plain",
            };
            text.extend_from_slice(
                format!(
                    "{n},Customer {n},Dhaka,{}.{:02},{note}\r\n",
                    n % 9999,
                    n % 100
                )
                .as_bytes(),
            );
        }
        let mb = text.len() as f64 / (1024.0 * 1024.0);
        let time = |label: &str, run: &dyn Fn() -> u64| {
            let started = std::time::Instant::now();
            let rows = run();
            let secs = started.elapsed().as_secs_f64();
            println!(
                "{label:<22} {rows} rows  {:>7.1} ms  {:>7.0} MiB/s",
                secs * 1e3,
                mb / secs
            );
            rows
        };
        let bytes = time("byte-by-byte machine", &|| {
            let mut machine = Machine::new(b',');
            let mut rows = 0;
            for &b in &text {
                if machine.feed(b) == Step::RowEnd {
                    rows += 1;
                }
            }
            rows
        });
        let lines = time("newline count only", &|| {
            memchr::memchr_iter(b'\n', &text).count() as u64
        });
        let fast = time("memchr row scanner", &|| {
            count_with(&text, b',', CHUNK, FIRST_INTERVAL, MAX_CHECKPOINTS)
                .0
                .rows
        });
        assert_eq!(bytes, fast);
        assert!(lines > fast);
        let path =
            std::env::temp_dir().join(format!("lucis-table-bench-{}.csv", std::process::id()));
        std::fs::write(&path, &text).unwrap();
        let table = Table::open(&path).unwrap();
        let from_disk = time("Table::count (disk)", &|| {
            table
                .count(&CancelToken::default(), &Progress::default())
                .unwrap()
                .rows
        });
        let last = time("page at last row", &|| {
            table
                .page((0, 0), fast - 20, 20, &CancelToken::default())
                .unwrap()
                .rows
                .len() as u64
        });
        std::fs::remove_file(path).unwrap();
        assert_eq!((from_disk, last), (fast, 20));
    }
}
