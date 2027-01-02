//! Application SQL, scope and result policy over the shared Windows Search transport.

#![forbid(unsafe_code)]

use std::{
    ops::ControlFlow,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

use lucis_rover_core::{filter, tasks::CancelToken};
use lucis_rover_platform::search::windows_search::{self as native, Hit, QueryReport, QuerySink};

use crate::search::{SearchReport, SearchRequest, SearchResult};

pub(crate) use native::Coverage;

/// Index rows read per result wanted: hidden or rechecked rows can be left out.
const ROWS_PER_RESULT: usize = 2;
const MAX_REPORTED_ERRORS: usize = 12;
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

pub(crate) fn coverage(root: &Path, cancel: &CancelToken) -> Result<Coverage, String> {
    if cancel.is_cancelled() {
        return Ok(Coverage::Cancelled);
    }
    native::coverage(&scope_url(root), cancel)
}

pub(crate) fn service_running() -> Result<bool, String> {
    native::service_running()
}

/// Name matching is rechecked with the same wildcard rules as recursive search. `on_hit`
/// hears about each result as it is found.
pub(crate) fn run(
    request: &SearchRequest,
    cancel: &AtomicBool,
    on_hit: &mut dyn FnMut(&Path),
) -> Result<SearchReport, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(SearchReport {
            indexed: true,
            cancelled: true,
            ..Default::default()
        });
    }
    run_query(request, cancel, on_hit, native::query)
}

fn run_query(
    request: &SearchRequest,
    cancel: &AtomicBool,
    on_hit: &mut dyn FnMut(&Path),
    query: impl FnOnce(&str, usize, &mut dyn QuerySink, &AtomicBool) -> Result<QueryReport, String>,
) -> Result<SearchReport, String> {
    let mut projection = Projection {
        request,
        on_hit,
        report: SearchReport {
            indexed: true,
            ..Default::default()
        },
    };
    let report = query(&build_sql(request), rows(request), &mut projection, cancel)?;
    projection.report.truncated = report.truncated;
    projection.report.cancelled = report.cancelled;
    Ok(projection.report)
}

/// The most index rows to read for `request` (0 = all of them).
fn rows(request: &SearchRequest) -> usize {
    request.limit.saturating_mul(ROWS_PER_RESULT)
}

struct Projection<'a> {
    request: &'a SearchRequest,
    on_hit: &'a mut dyn FnMut(&Path),
    report: SearchReport,
}

impl QuerySink for Projection<'_> {
    fn hit(&mut self, Hit { path, attrs, size }: Hit) -> ControlFlow<()> {
        let request = self.request;
        let report = &mut self.report;
        if !request.include_hidden && attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
            return ControlFlow::Continue(());
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        if !filter::matches(&name, &request.name_pattern) {
            return ControlFlow::Continue(());
        }
        let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        let modified = if request.modified == (None, None) {
            None
        } else {
            match std::fs::metadata(lucis_rover_platform::fs::os_path(&path))
                .and_then(|metadata| metadata.modified())
            {
                Ok(modified) => Some(modified),
                Err(error) => {
                    record_error(report, format!("{}: {error}", path.display()));
                    return ControlFlow::Continue(());
                }
            }
        };
        if !request.accepts(is_dir, ext, size, modified) {
            return ControlFlow::Continue(());
        }
        if request.limit != 0 && report.results.len() == request.limit {
            return ControlFlow::Break(());
        }
        (self.on_hit)(&path);
        report.results.push(SearchResult { path });
        ControlFlow::Continue(())
    }

    fn error(&mut self, error: String) {
        record_error(&mut self.report, error);
    }
}

fn record_error(report: &mut SearchReport, error: String) {
    report.error_count += 1;
    if report.errors.len() < MAX_REPORTED_ERRORS {
        report.errors.push(error);
    }
}

fn scope_url(root: &Path) -> String {
    let mut s = root.to_string_lossy().replace('\\', "/");
    if let Some(rest) = s.strip_prefix("//?/") {
        s = rest.to_owned();
    }
    if !s.ends_with('/') {
        s.push('/');
    }
    format!("file:{s}")
}

fn quote(s: &str) -> String {
    s.replace('\'', "''")
}

/// Converts a name filter to a SQL `LIKE` pattern: `*`/`?` become `%`/`_`, LIKE's own
/// special characters are bracketed, and a plain word matches anywhere in the name.
fn like_pattern(pattern: &str) -> String {
    let wild = pattern.contains(['*', '?']);
    let mut out = String::new();
    if !wild {
        out.push('%');
    }
    for c in pattern.chars() {
        match c {
            '*' => out.push('%'),
            '?' => out.push('_'),
            '%' | '_' | '[' => {
                out.push('[');
                out.push(c);
                out.push(']');
            }
            _ => out.push(c),
        }
    }
    if !wild {
        out.push('%');
    }
    quote(&out)
}

pub(crate) fn build_sql(request: &SearchRequest) -> String {
    let top = match rows(request) {
        0 => String::new(),
        n => format!("TOP {n} "),
    };
    let mut sql = format!(
        "SELECT {top}System.ItemPathDisplay, System.FileAttributes, System.Size \
         FROM SystemIndex WHERE SCOPE='{}'",
        quote(&scope_url(&request.root))
    );
    if !request.name_pattern.is_empty() {
        sql.push_str(&format!(
            " AND System.FileName LIKE '{}'",
            like_pattern(&request.name_pattern)
        ));
    }
    match request.kind {
        crate::search::FileKind::Any => {}
        crate::search::FileKind::Folders => sql.push_str(" AND System.Kind = 'folder'"),
        k => {
            let list: Vec<String> = k.extensions().iter().map(|e| format!("'.{e}'")).collect();
            sql.push_str(&format!(
                " AND System.FileExtension IN ({})",
                list.join(",")
            ));
        }
    }
    if let Some(lo) = request.size.0 {
        sql.push_str(&format!(" AND System.Size >= {lo}"));
    }
    if let Some(hi) = request.size.1 {
        sql.push_str(&format!(" AND System.Size < {hi}"));
    }
    let when = |t: std::time::SystemTime| {
        chrono::DateTime::<chrono::Utc>::from(t)
            .format("%Y-%m-%d %H:%M:%S")
            .to_string()
    };
    if let Some(lo) = request.modified.0 {
        sql.push_str(&format!(" AND System.DateModified >= '{}'", when(lo)));
    }
    if let Some(hi) = request.modified.1 {
        sql.push_str(&format!(" AND System.DateModified < '{}'", when(hi)));
    }
    let content = request.content_pattern.trim();
    if !content.is_empty() {
        let phrase = content.replace('"', "");
        sql.push_str(&format!(
            " AND CONTAINS(System.Search.Contents, '\"{}\"')",
            quote(&phrase)
        ));
    }
    sql
}

#[cfg(test)]
mod tests;
