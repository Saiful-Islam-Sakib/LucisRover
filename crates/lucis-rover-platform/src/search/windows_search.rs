//! Owned SystemIndex OLE DB transport. Callers own SQL and result/filter policy.

use std::{
    ffi::OsString,
    mem::offset_of,
    ops::ControlFlow,
    os::windows::ffi::OsStringExt,
    path::{Component, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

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

const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const COLUMNS: usize = 3;
const BATCH: usize = 64;
const MAX_PATH_UNITS: usize = 32_768;
const MAX_QUERY_UNITS: usize = 65_536;

#[derive(Debug)]
pub struct Hit {
    pub path: PathBuf,
    pub attrs: u32,
    pub size: Option<u64>,
}

#[derive(Debug, Default)]
pub struct QueryReport {
    pub truncated: bool,
    pub cancelled: bool,
}

/// Called synchronously outside native ABI frames, in encounter order.
/// A stopped consumer still receives cleanup diagnostics before query returns.
pub trait QuerySink {
    fn hit(&mut self, hit: Hit) -> ControlFlow<()>;
    fn error(&mut self, error: String);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    Indexed,
    NotIndexed,
    Stopped,
    Cancelled,
}

/// Whether the Windows Search service (WSearch) is running. COM calls into a stopped service
/// can block for minutes, so this is checked first.
pub fn service_running() -> Result<bool, String> {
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
pub fn coverage(url: &str, cancel: &CancelToken) -> Result<Coverage, String> {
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
    let _apartment = crate::com::Apartment::mta()
        .map_err(|error| format!("Windows Search COM initialization failed: {error}"))?;
    let included = indexed(url).map_err(|error| format!("Windows Search scope: {error}"))?;
    if cancel.is_cancelled() {
        Ok(Coverage::Cancelled)
    } else if included {
        Ok(Coverage::Indexed)
    } else {
        Ok(Coverage::NotIndexed)
    }
}

fn indexed(url: &str) -> windows::core::Result<bool> {
    // SAFETY: The caller owns its apartment; each native interface output is owned.
    let manager: ISearchManager =
        unsafe { CoCreateInstance(&CSearchManager, None, CLSCTX_LOCAL_SERVER)? };
    // SAFETY: The catalog name is retained for the synchronous call and both
    // returned interfaces are managed COM references on this apartment.
    let scope = unsafe {
        manager
            .GetCatalog(&HSTRING::from("SystemIndex"))?
            .GetCrawlScopeManager()?
    };
    let url = HSTRING::from(url);
    // SAFETY: The caller-provided scope URL remains live through the native call.
    Ok(unsafe { scope.IncludedInCrawlScope(&url)? }.as_bool())
}

/// Runs an owned read of at most `max_rows` rows (0 = to the end). The sink handles rows and
/// diagnostics on the calling thread.
pub fn query(
    sql: &str,
    max_rows: usize,
    sink: &mut dyn QuerySink,
    cancel: &AtomicBool,
) -> Result<QueryReport, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(QueryReport {
            cancelled: true,
            ..Default::default()
        });
    }
    let _apartment = crate::com::Apartment::mta()
        .map_err(|error| format!("Windows Search COM initialization failed: {error}"))?;
    query_initialized(sql, max_rows, sink, cancel)
        .map_err(|error| format!("Windows Search: {error}"))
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

    fn parsed(&self) -> Result<Hit, String> {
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
        Ok(Hit {
            path,
            attrs: self.attrs,
            size,
        })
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

fn query_initialized(
    sql: &str,
    max_rows: usize,
    sink: &mut dyn QuerySink,
    cancel: &AtomicBool,
) -> Result<QueryReport, String> {
    if sql.contains('\0') || sql.encode_utf16().count() > MAX_QUERY_UNITS {
        return Err("Native search query contains NUL or exceeds its UTF-16 limit".into());
    }
    if cancel.load(Ordering::Acquire) {
        return Ok(QueryReport {
            cancelled: true,
            ..Default::default()
        });
    }
    let mut source = Source::open().map_err(|error| format!("Data source: {error}"))?;
    let result = if cancel.load(Ordering::Acquire) {
        Ok(QueryReport {
            cancelled: true,
            ..Default::default()
        })
    } else {
        source
            .rows(sql)
            .map_err(|error| format!("Index command: {error}"))
            .and_then(|rows| query_rows(&rows, max_rows, sink, cancel))
    };
    finish_report(result, source.close(), sink)
}

fn query_rows(
    rowset: &IRowset,
    max_rows: usize,
    sink: &mut dyn QuerySink,
    cancel: &AtomicBool,
) -> Result<QueryReport, String> {
    if cancel.load(Ordering::Acquire) {
        return Ok(QueryReport {
            cancelled: true,
            ..Default::default()
        });
    }
    let mut accessor = Accessor::new(rowset)?;
    let result = read_rows(rowset, &accessor, max_rows, sink, cancel);
    finish_report(result, accessor.close(), sink)
}

fn read_rows(
    rowset: &IRowset,
    accessor: &Accessor,
    max_rows: usize,
    sink: &mut dyn QuerySink,
    cancel: &AtomicBool,
) -> Result<QueryReport, String> {
    let mut report = QueryReport::default();
    let mut row = Box::new(Row::default());
    let mut visited = 0;
    loop {
        if cancel.load(Ordering::Acquire) {
            report.cancelled = true;
            break;
        }
        let want = if max_rows == 0 {
            BATCH
        } else {
            BATCH.min(max_rows - visited)
        };
        let (mut batch, status) = match Rows::fetch(rowset, want) {
            Ok(batch) => batch,
            Err(error) if visited != 0 => {
                sink.error(error);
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
                sink.error(format!("Couldn't read index row {visited}: {error}"));
                continue;
            }
            if cancel.load(Ordering::Acquire) {
                report.cancelled = true;
                break;
            }
            let hit = match row.parsed() {
                Ok(row) => row,
                Err(error) => {
                    sink.error(format!(
                        "Index row {visited}: {error} (GetData {data_status})"
                    ));
                    continue;
                }
            };
            if data_status != S_OK {
                sink.error(format!(
                    "Index row {visited} returned a warning ({data_status})"
                ));
            }
            if sink.hit(hit).is_break() {
                report.truncated = true;
                break;
            }
        }
        let cleanup = batch.close();
        let cleanup_failed = cleanup.is_err();
        if let Err(error) = cleanup {
            sink.error(error);
        }
        let warned = warning.is_some();
        if let Some(warning) = warning {
            sink.error(warning);
        }
        // SQL TOP uses this same cap; EOF at the cap cannot prove scoped coverage.
        if max_rows != 0 && visited == max_rows {
            report.truncated = true;
        }
        if eof || warned || cleanup_failed || report.truncated || report.cancelled {
            break;
        }
    }
    report.cancelled |= cancel.load(Ordering::Acquire);
    Ok(report)
}

fn finish_report(
    result: Result<QueryReport, String>,
    cleanup: Result<(), String>,
    sink: &mut dyn QuerySink,
) -> Result<QueryReport, String> {
    match result {
        Ok(report) => {
            if let Err(error) = cleanup {
                sink.error(error);
            }
            Ok(report)
        }
        Err(error) => with_cleanup(Err(error), cleanup),
    }
}

#[cfg(test)]
mod row_tests;
