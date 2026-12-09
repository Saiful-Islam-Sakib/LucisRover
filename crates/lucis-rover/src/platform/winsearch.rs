//! Windows Search index queries (the `SystemIndex` catalog over OLE DB), used for fast name and
//! content search in indexed folders. Callers fall back to the recursive walk when the folder isn't
//! indexed, the service isn't running, or the query fails.

use std::{
    ffi::OsString,
    mem::offset_of,
    os::windows::ffi::OsStringExt,
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use lucis_rover_core::filter;
use lucis_rover_core::tasks::CancelToken;
use windows::{
    Win32::{
        Foundation::S_OK,
        System::{
            Com::{CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, CoCreateInstance},
            Search::{
                CSearchManager, DB_S_ENDOFROWSET, DBACCESSOR_ROWDATA, DBBINDING, DBBINDSTATUS_OK,
                DBMEMOWNER_CLIENTOWNED, DBPARAMIO_NOTPARAM, DBPART_LENGTH, DBPART_STATUS,
                DBPART_VALUE, DBSTATUS_E_UNAVAILABLE, DBSTATUS_S_ISNULL, DBSTATUS_S_OK, DBTYPE_UI4,
                DBTYPE_UI8, DBTYPE_WSTR, HACCESSOR, IAccessor, ICommandText, IDBCreateCommand,
                IDBCreateSession, IDBInitialize, IDataInitialize, IRowset, ISearchManager,
                MSDAINITIALIZE,
            },
            Services::{
                CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
                SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
            },
        },
    },
    core::{GUID, HRESULT, HSTRING, IUnknown, Interface},
};

use crate::search::{SearchReport, SearchRequest, SearchResult};

const MAX_RESULTS: usize = 1_000;
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const COLUMNS: usize = 3;
const BATCH: usize = 64;
const MAX_PATH_UNITS: usize = 32_768;
const MAX_QUERY_UNITS: usize = 65_536;
const MAX_NATIVE_ROWS: usize = MAX_RESULTS * 2;
const MAX_REPORTED_ERRORS: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Coverage {
    Indexed,
    NotIndexed,
    Stopped,
    Cancelled,
}

/// Whether the Windows Search service (WSearch) is running. COM calls into a stopped service
/// can block for minutes, so this is checked first.
fn service_running() -> Result<bool, String> {
    // SAFETY: Handles are opened for read-only service queries and closed on every result path;
    // the service name and status buffer remain valid for each synchronous native call.
    unsafe {
        let scm = OpenSCManagerW(None, None, SC_MANAGER_CONNECT)
            .map_err(|error| format!("Couldn't inspect Windows Search service: {error}"))?;
        let result = match OpenServiceW(scm, &HSTRING::from("WSearch"), SERVICE_QUERY_STATUS) {
            Ok(svc) => {
                let mut status = SERVICE_STATUS::default();
                let result = QueryServiceStatus(svc, &mut status)
                    .map(|()| status.dwCurrentState == SERVICE_RUNNING)
                    .map_err(|error| format!("Couldn't query Windows Search service: {error}"));
                with_cleanup(
                    result,
                    CloseServiceHandle(svc).map_err(|error| {
                        format!("Couldn't close Windows Search service handle: {error}")
                    }),
                )
            }
            Err(error) => Err(format!("Couldn't open Windows Search service: {error}")),
        };
        with_cleanup(
            result,
            CloseServiceHandle(scm)
                .map_err(|error| format!("Couldn't close Windows Search service manager: {error}")),
        )
    }
}

fn with_cleanup<T>(result: Result<T, String>, cleanup: Result<(), String>) -> Result<T, String> {
    match (result, cleanup) {
        (Ok(value), Ok(())) => Ok(value),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(format!("{error}\n{cleanup}")),
    }
}

/// Runs only inside the owned scope worker; cancellation is checked around native calls.
pub(crate) fn coverage(root: &Path, cancel: &CancelToken) -> Result<Coverage, String> {
    if cancel.is_cancelled() {
        return Ok(Coverage::Cancelled);
    }
    let running = service_running()?;
    if cancel.is_cancelled() {
        return Ok(Coverage::Cancelled);
    }
    if !running {
        return Ok(Coverage::Stopped);
    }
    let _apartment = lucis_rover_platform::com::Apartment::mta()
        .map_err(|error| format!("Windows Search COM initialization failed: {error}"))?;
    let included = indexed(root).map_err(|error| format!("Windows Search scope: {error}"))?;
    if cancel.is_cancelled() {
        Ok(Coverage::Cancelled)
    } else if included {
        Ok(Coverage::Indexed)
    } else {
        Ok(Coverage::NotIndexed)
    }
}

fn indexed(root: &Path) -> windows::core::Result<bool> {
    let manager: ISearchManager =
        unsafe { CoCreateInstance(&CSearchManager, None, CLSCTX_LOCAL_SERVER)? };
    let scope = unsafe {
        manager
            .GetCatalog(&HSTRING::from("SystemIndex"))?
            .GetCrawlScopeManager()?
    };
    let url = HSTRING::from(scope_url(root));
    Ok(unsafe { scope.IncludedInCrawlScope(&url)? }.as_bool())
}

/// Runs the search through the index. Name matching is re-checked locally, so results follow the
/// same wildcard rules as the recursive search; content matching uses the index's word search.
pub(crate) fn run(request: &SearchRequest, cancel: &AtomicBool) -> Result<SearchReport, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(SearchReport {
            indexed: true,
            cancelled: true,
            ..Default::default()
        });
    }
    let _apartment = lucis_rover_platform::com::Apartment::mta()
        .map_err(|error| format!("Windows Search COM initialization failed: {error}"))?;
    let sql = build_sql(request);
    query(&sql, request, cancel).map_err(|error| format!("Windows Search: {error}"))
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
    let mut sql = format!(
        "SELECT TOP {} System.ItemPathDisplay, System.FileAttributes, System.Size \
         FROM SystemIndex WHERE SCOPE='{}'",
        MAX_NATIVE_ROWS,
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

#[repr(C)]
struct Row {
    path: [u16; MAX_PATH_UNITS],
    attrs: u32,
    size: u64,
    length: [usize; COLUMNS],
    status: [u32; COLUMNS],
}

impl Default for Row {
    fn default() -> Self {
        Self {
            path: [0; MAX_PATH_UNITS],
            attrs: 0,
            size: 0,
            length: [0; COLUMNS],
            status: [DBSTATUS_E_UNAVAILABLE.0 as u32; COLUMNS],
        }
    }
}

impl Row {
    fn bindings() -> [DBBINDING; COLUMNS] {
        let columns = [
            (
                offset_of!(Row, path),
                size_of::<[u16; MAX_PATH_UNITS]>(),
                DBTYPE_WSTR.0,
            ),
            (offset_of!(Row, attrs), size_of::<u32>(), DBTYPE_UI4.0),
            (offset_of!(Row, size), size_of::<u64>(), DBTYPE_UI8.0),
        ];
        std::array::from_fn(|i| {
            let (value, max_len, ty) = columns[i];
            DBBINDING {
                iOrdinal: i + 1,
                obValue: value,
                obLength: offset_of!(Row, length) + i * size_of::<usize>(),
                obStatus: offset_of!(Row, status) + i * size_of::<u32>(),
                dwPart: (DBPART_VALUE.0 | DBPART_STATUS.0 | DBPART_LENGTH.0) as u32,
                dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
                eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
                cbMaxLen: max_len,
                wType: ty as u16,
                ..Default::default()
            }
        })
    }

    fn parsed(&self) -> Result<(PathBuf, u32, Option<u64>), String> {
        for (i, label) in ["path", "attributes", "size"].into_iter().enumerate() {
            if self.status[i] != DBSTATUS_S_OK.0 as u32
                && !(i == 2 && self.status[i] == DBSTATUS_S_ISNULL.0 as u32)
            {
                return Err(format!(
                    "Invalid {label} column (DBSTATUS {})",
                    self.status[i]
                ));
            }
        }
        let bytes = self.length[0];
        if bytes == 0 || !bytes.is_multiple_of(size_of::<u16>()) {
            return Err("Invalid path column byte length".into());
        }
        let units = bytes / size_of::<u16>();
        if units >= self.path.len() || self.path[units] != 0 || self.path[..units].contains(&0) {
            return Err("Unterminated, truncated or NUL-containing path column".into());
        }
        let path = PathBuf::from(OsString::from_wide(&self.path[..units]));
        if !path.is_absolute() || path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err("Index path must be absolute and contain no parent traversal".into());
        }
        if self.length[1] != size_of::<u32>() {
            return Err("Invalid attributes column byte length".into());
        }
        let size = if self.status[2] == DBSTATUS_S_ISNULL.0 as u32 {
            None
        } else if self.length[2] == size_of::<u64>() {
            Some(self.size)
        } else {
            return Err("Invalid size column byte length".into());
        };
        Ok((path, self.attrs, size))
    }
}

struct Source {
    inner: IDBInitialize,
    initialized: bool,
}

impl Source {
    fn open() -> windows::core::Result<Self> {
        // SAFETY: Native out parameters are owned COM interfaces and the connection
        // string lives through the synchronous call. The caller owns its apartment.
        unsafe {
            let init: IDataInitialize =
                CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
            let mut source: Option<IUnknown> = None;
            init.GetDataSource(
                None,
                CLSCTX_INPROC_SERVER.0,
                &HSTRING::from(
                    "Provider=Search.CollatorDSO;Extended Properties='Application=Windows';",
                ),
                &IDBInitialize::IID,
                &mut source,
            )?;
            Self::initialize(source.ok_or_else(windows::core::Error::empty)?.cast()?)
        }
    }

    fn initialize(inner: IDBInitialize) -> windows::core::Result<Self> {
        // SAFETY: The owned data source is initialized on the caller's COM apartment.
        unsafe { inner.Initialize()? };
        Ok(Self {
            inner,
            initialized: true,
        })
    }

    fn rows(&self, sql: &str) -> windows::core::Result<IRowset> {
        // SAFETY: All interface out parameters are owned; SQL is NUL-free and its
        // storage remains valid through SetCommandText. Returned rows own their session.
        unsafe {
            let session: IDBCreateCommand = self
                .inner
                .cast::<IDBCreateSession>()?
                .CreateSession(None, &IDBCreateCommand::IID)?
                .cast()?;
            let command: ICommandText = session.CreateCommand(None, &ICommandText::IID)?.cast()?;
            command.SetCommandText(&DBGUID_DEFAULT, &HSTRING::from(sql))?;
            let mut rows: Option<IUnknown> = None;
            command.Execute(None, &IRowset::IID, None, None, Some(&mut rows))?;
            rows.ok_or_else(windows::core::Error::empty)?.cast()
        }
    }

    fn close(&mut self) -> Result<(), String> {
        if !std::mem::replace(&mut self.initialized, false) {
            return Ok(());
        }
        // SAFETY: Rows, commands and sessions have been released before explicit
        // close. During unwinding their later declarations drop before this guard.
        unsafe { self.inner.Uninitialize() }
            .map_err(|error| format!("Couldn't uninitialize search data source: {error}"))
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!("{error}");
        }
    }
}

struct Accessor {
    inner: IAccessor,
    handle: HACCESSOR,
}

impl Accessor {
    fn new(rows: &IRowset) -> Result<Self, String> {
        let mut accessor = Self {
            inner: rows
                .cast()
                .map_err(|error| format!("Row accessor: {error}"))?,
            handle: HACCESSOR::default(),
        };
        let bindings = Row::bindings();
        let mut statuses = [u32::MAX; COLUMNS];
        // SAFETY: repr(C) Row contains only consumer-owned fixed buffers and
        // scalars. offset_of! supplies aligned, nonoverlapping value/length/status
        // locations within its exact size; all binding/status outputs remain live.
        let created = unsafe {
            accessor.inner.CreateAccessor(
                DBACCESSOR_ROWDATA.0 as u32,
                COLUMNS,
                bindings.as_ptr(),
                size_of::<Row>(),
                &mut accessor.handle,
                Some(statuses.as_mut_ptr()),
            )
        };
        let error = if let Err(error) = created {
            Some(format!("Couldn't create row accessor: {error}"))
        } else if accessor.handle.is_invalid() {
            Some("Search provider returned an empty accessor".into())
        } else {
            statuses
                .iter()
                .position(|&status| status != DBBINDSTATUS_OK.0 as u32)
                .map(|i| {
                    format!(
                        "Invalid binding for column {} (DBBINDSTATUS {})",
                        i + 1,
                        statuses[i]
                    )
                })
        };
        if let Some(error) = error {
            return with_cleanup(Err(error), accessor.close());
        }
        Ok(accessor)
    }

    fn close(&mut self) -> Result<(), String> {
        let handle = std::mem::take(&mut self.handle);
        if handle.is_invalid() {
            return Ok(());
        }
        // SAFETY: This guard owns exactly one accessor reference and disarms
        // before releasing it, including when native release reports failure.
        unsafe { self.inner.ReleaseAccessor(handle, None) }
            .map_err(|error| format!("Couldn't release search row accessor: {error}"))
    }
}

impl Drop for Accessor {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!("{error}");
        }
    }
}

struct Rows<'a> {
    inner: &'a IRowset,
    handles: [usize; BATCH],
    count: usize,
}

impl<'a> Rows<'a> {
    fn fetch(inner: &'a IRowset, requested: usize) -> Result<(Self, HRESULT), String> {
        if requested == 0 || requested > BATCH {
            return Err("Invalid native row batch size".into());
        }
        let mut rows = Self {
            inner,
            handles: [0; BATCH],
            count: 0,
        };
        let mut obtained = 0;
        let expected = rows.handles.as_mut_ptr();
        let mut returned = expected;
        // SAFETY: A nonnull incoming pointer selects the consumer-owned buffer.
        // requested never exceeds its BATCH slots; count and pointer outputs are
        // checked before constructing a slice. No returned foreign pointer is read.
        let status = unsafe {
            (Interface::vtable(inner).GetNextRows)(
                Interface::as_raw(inner),
                0,
                0,
                requested as isize,
                &mut obtained,
                &mut returned,
            )
        };
        let error = if obtained > requested
            || (returned != expected && (obtained != 0 || !returned.is_null()))
        {
            Some(
                "Search provider broke its row-buffer contract; native cleanup is unconfirmed"
                    .into(),
            )
        } else if status.is_err() {
            Some(format!("Couldn't fetch index rows: {status}"))
        } else if rows.handles[..obtained].contains(&0) {
            Some("Search provider returned an empty row handle".into())
        } else {
            None
        };
        if let Some(error) = error {
            // Only our initialized buffer is inspected, even for an invalid
            // returned count/pointer. Retain every nonzero handle written there.
            for i in 0..BATCH {
                if rows.handles[i] != 0 {
                    rows.handles[rows.count] = rows.handles[i];
                    rows.count += 1;
                }
            }
            return with_cleanup(Err(error), rows.close());
        }
        rows.count = obtained;
        Ok((rows, status))
    }

    fn close(&mut self) -> Result<(), String> {
        let count = std::mem::take(&mut self.count);
        if count == 0 {
            return Ok(());
        }
        let mut statuses = [u32::MAX; BATCH];
        // SAFETY: Each retained handle came from this rowset and is released once
        // per returned reference. Status storage has one initialized slot per row.
        unsafe {
            self.inner.ReleaseRows(
                count,
                self.handles.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                statuses.as_mut_ptr(),
            )
        }
        .map_err(|error| format!("Couldn't release search rows: {error}"))?;
        if let Some(status) = statuses[..count].iter().find(|&&status| status != 0) {
            return Err(format!(
                "Couldn't release a search row (DBROWSTATUS {status})"
            ));
        }
        Ok(())
    }
}

impl Drop for Rows<'_> {
    fn drop(&mut self) {
        if let Err(error) = self.close() {
            eprintln!("{error}");
        }
    }
}

fn query(sql: &str, request: &SearchRequest, cancel: &AtomicBool) -> Result<SearchReport, String> {
    if sql.contains('\0') || sql.encode_utf16().count() > MAX_QUERY_UNITS {
        return Err("Native search query contains NUL or exceeds its UTF-16 limit".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(SearchReport {
            indexed: true,
            cancelled: true,
            ..Default::default()
        });
    }
    let mut source = Source::open().map_err(|error| format!("Data source: {error}"))?;
    let result = if cancel.load(Ordering::Acquire) {
        Ok(SearchReport {
            indexed: true,
            cancelled: true,
            ..Default::default()
        })
    } else {
        source
            .rows(sql)
            .map_err(|error| format!("Index command: {error}"))
            .and_then(|rows| query_rows(&rows, request, cancel))
    };
    finish_report(result, source.close())
}

fn query_rows(
    rowset: &IRowset,
    request: &SearchRequest,
    cancel: &AtomicBool,
) -> Result<SearchReport, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(SearchReport {
            indexed: true,
            cancelled: true,
            ..Default::default()
        });
    }
    let mut accessor = Accessor::new(rowset)?;
    let result = read_rows(rowset, &accessor, request, cancel);
    finish_report(result, accessor.close())
}

fn read_rows(
    rowset: &IRowset,
    accessor: &Accessor,
    request: &SearchRequest,
    cancel: &AtomicBool,
) -> Result<SearchReport, String> {
    let mut report = SearchReport {
        indexed: true,
        ..Default::default()
    };
    let mut row = Box::new(Row::default());
    let mut visited = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            report.cancelled = true;
            break;
        }
        let (mut batch, status) = match Rows::fetch(rowset, BATCH.min(MAX_NATIVE_ROWS - visited)) {
            Ok(batch) => batch,
            Err(error) if visited != 0 => {
                record_error(&mut report, error);
                break;
            }
            Err(error) => return Err(error),
        };
        let eof = status == DB_S_ENDOFROWSET;
        let warning = if status != S_OK && !eof {
            Some(format!("Index fetch was incomplete ({status})"))
        } else if batch.count == 0 && !eof {
            Some("Index fetch returned no rows without end-of-rowset".into())
        } else {
            None
        };
        for &handle in &batch.handles[..batch.count] {
            if cancel.load(Ordering::Acquire) {
                report.cancelled = true;
                break;
            }
            visited += 1;
            *row = Row::default();
            // SAFETY: This row belongs to the live batch and accessor. Row's exact
            // consumer-owned buffers/lengths/statuses match the registered bindings;
            // no provider-allocated VARIANT/BSTR payload requires partial cleanup.
            let data_status = unsafe {
                (Interface::vtable(rowset).GetData)(
                    Interface::as_raw(rowset),
                    handle,
                    accessor.handle,
                    (&raw mut *row).cast(),
                )
            };
            if let Err(error) = data_status.ok() {
                record_error(
                    &mut report,
                    format!("Couldn't read index row {visited}: {error}"),
                );
                continue;
            }
            if cancel.load(Ordering::Acquire) {
                report.cancelled = true;
                break;
            }
            let (path, attrs, size) = match row.parsed() {
                Ok(row) => row,
                Err(error) => {
                    record_error(
                        &mut report,
                        format!("Index row {visited}: {error} (GetData {data_status})"),
                    );
                    continue;
                }
            };
            if data_status != S_OK {
                record_error(
                    &mut report,
                    format!("Index row {visited} returned a warning ({data_status})"),
                );
            }
            if !request.include_hidden
                && attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
            {
                continue;
            }
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !filter::matches(&name, &request.name_pattern) {
                continue;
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
                        record_error(&mut report, format!("{}: {error}", path.display()));
                        continue;
                    }
                }
            };
            if !request.accepts(is_dir, ext, size, modified) {
                continue;
            }
            if report.results.len() == MAX_RESULTS {
                report.truncated = true;
                break;
            }
            report.results.push(SearchResult {
                path,
                is_dir,
                size: if is_dir { None } else { size },
                snippet: None,
            });
        }
        let cleanup = batch.close();
        let cleanup_failed = cleanup.is_err();
        if let Err(error) = cleanup {
            record_error(&mut report, error);
        }
        let warned = warning.is_some();
        if let Some(warning) = warning {
            record_error(&mut report, warning);
        }
        // SQL TOP uses this same cap; EOF at the cap cannot prove scoped coverage.
        if visited == MAX_NATIVE_ROWS {
            report.truncated = true;
        }
        if eof || warned || cleanup_failed || report.truncated || report.cancelled {
            break;
        }
    }
    report.cancelled |= cancel.load(Ordering::Acquire);
    Ok(report)
}

fn record_error(report: &mut SearchReport, error: String) {
    report.error_count += 1;
    if report.errors.len() < MAX_REPORTED_ERRORS {
        report.errors.push(error);
    }
}

fn finish_report(
    result: Result<SearchReport, String>,
    cleanup: Result<(), String>,
) -> Result<SearchReport, String> {
    match result {
        Ok(mut report) => {
            if let Err(error) = cleanup {
                record_error(&mut report, error);
            }
            Ok(report)
        }
        Err(error) => with_cleanup(Err(error), cleanup),
    }
}

#[cfg(test)]
mod row_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchOptions;

    fn request(name: &str, content: &str) -> SearchRequest {
        SearchRequest::new(SearchOptions {
            root: r"C:\Users\it's".into(),
            name_pattern: name.into(),
            content_pattern: content.into(),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn adds_type_size_and_date_filters() {
        let req = SearchRequest::new(SearchOptions {
            root: r"C:\x".into(),
            kind: crate::search::FileKind::Archives,
            size: (Some(1024), Some(2048)),
            modified: (Some(std::time::SystemTime::UNIX_EPOCH), None),
            ..Default::default()
        })
        .unwrap();
        let sql = build_sql(&req);
        assert!(
            sql.contains("System.FileExtension IN ('.zip','.7z'"),
            "{sql}"
        );
        assert!(
            sql.contains("System.Size >= 1024 AND System.Size < 2048"),
            "{sql}"
        );
        assert!(
            sql.contains("System.DateModified >= '1970-01-01 00:00:00'"),
            "{sql}"
        );
    }

    #[test]
    fn builds_escaped_queries() {
        let sql = build_sql(&request("*.rs", ""));
        assert!(sql.contains("SCOPE='file:C:/Users/it''s/'"), "{sql}");
        assert!(sql.contains("System.FileName LIKE '%.rs'"), "{sql}");
        assert!(!sql.contains("CONTAINS"));

        let sql = build_sql(&request("50%_off", "say \"hi\" o'k"));
        assert!(sql.contains("LIKE '%50[%][_]off%'"), "{sql}");
        assert!(
            sql.contains("CONTAINS(System.Search.Contents, '\"say hi o''k\"')"),
            "{sql}"
        );
    }

    /// Needs Windows Search and an explicitly supplied, nonempty indexed fixture folder.
    #[test]
    #[ignore]
    fn queries_the_live_index() {
        let root = std::env::var_os("LUCIS_ROVER_WINDOWS_SEARCH_TEST_ROOT")
            .map(PathBuf::from)
            .expect("Set LUCIS_ROVER_WINDOWS_SEARCH_TEST_ROOT to an owned indexed fixture folder");
        assert_eq!(
            coverage(&root, &CancelToken::default()).unwrap(),
            Coverage::Indexed
        );
        let req = SearchRequest::new(SearchOptions {
            root,
            name_pattern: "*".into(),
            ..Default::default()
        })
        .unwrap();
        let report = run(&req, &AtomicBool::new(false)).unwrap();
        assert!(!report.results.is_empty());
    }
}
