//! Windows Search index queries (the `SystemIndex` catalog over OLE DB), used for fast name and
//! content search in indexed folders. Callers fall back to the recursive walk when the folder isn't
//! indexed, the service isn't running, or the query fails.

use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

use myproject_core::filter;
use windows::{
    Win32::System::{
        Com::{
            CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
            CoInitializeEx, CoUninitialize,
        },
        Search::{
            CSearchManager, DBACCESSOR_ROWDATA, DBBINDING, DBMEMOWNER_CLIENTOWNED,
            DBPARAMIO_NOTPARAM, DBPART_STATUS, DBPART_VALUE, DBSTATUS_S_OK, DBTYPE_VARIANT,
            HACCESSOR, IAccessor, ICommandText, IDBCreateCommand, IDBCreateSession, IDBInitialize,
            IDataInitialize, IRowset, ISearchManager, MSDAINITIALIZE,
        },
        Services::{
            CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
            SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_STATUS,
        },
        Variant::{
            VARIANT, VT_EMPTY, VT_NULL, VariantClear, VariantToString, VariantToUInt32,
            VariantToUInt64,
        },
    },
    core::{GUID, HSTRING, IUnknown, Interface},
};

use crate::search::{SearchReport, SearchRequest, SearchResult};

const MAX_RESULTS: usize = 1_000;
const DBGUID_DEFAULT: GUID = GUID::from_u128(0xc8b521fb_5cf3_11ce_ade5_00aa0044773d);
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
const COLUMNS: usize = 3;
const BATCH: usize = 64;

struct Com;

impl Com {
    fn init() -> Self {
        // Search threads are fresh, so this can't clash with an existing apartment.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Com
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

/// Whether the Windows Search service (WSearch) is running. COM calls into a stopped service
/// can block for minutes, so this is checked first.
pub(crate) fn service_running() -> bool {
    unsafe {
        let Ok(scm) = OpenSCManagerW(None, None, SC_MANAGER_CONNECT) else {
            return false;
        };
        let running = OpenServiceW(scm, &HSTRING::from("WSearch"), SERVICE_QUERY_STATUS)
            .ok()
            .is_some_and(|svc| {
                let mut status = SERVICE_STATUS::default();
                let ok = QueryServiceStatus(svc, &mut status).is_ok()
                    && status.dwCurrentState == SERVICE_RUNNING;
                let _ = CloseServiceHandle(svc);
                ok
            });
        let _ = CloseServiceHandle(scm);
        running
    }
}

/// Whether `root` is inside the folders Windows Search indexes. Gives up after a few seconds
/// (the stuck helper thread is left to finish on its own).
pub(crate) fn is_indexed(root: &Path) -> bool {
    let (tx, rx) = std::sync::mpsc::channel();
    let root = root.to_path_buf();
    std::thread::spawn(move || {
        let _com = Com::init();
        let _ = tx.send(indexed(&root).unwrap_or(false));
    });
    rx.recv_timeout(std::time::Duration::from_secs(3))
        .unwrap_or(false)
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
    let _com = Com::init();
    let sql = build_sql(request);
    query(&sql, request, cancel).map_err(|e| format!("Windows Search: {}", e.message()))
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
        MAX_RESULTS * 2,
        quote(&scope_url(&request.root))
    );
    if !request.name_pattern.is_empty() {
        sql.push_str(&format!(
            " AND System.FileName LIKE '{}'",
            like_pattern(&request.name_pattern)
        ));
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
    values: [VARIANT; COLUMNS],
    status: [u32; COLUMNS],
}

impl Row {
    fn clear(&mut self) {
        for v in &mut self.values {
            unsafe {
                let _ = VariantClear(v);
            }
        }
    }

    fn get(&self, i: usize) -> Option<&VARIANT> {
        let v = &self.values[i];
        let vt = unsafe { v.Anonymous.Anonymous.vt };
        (self.status[i] == DBSTATUS_S_OK.0 as u32 && vt != VT_EMPTY && vt != VT_NULL).then_some(v)
    }
}

fn query(
    sql: &str,
    request: &SearchRequest,
    cancel: &AtomicBool,
) -> windows::core::Result<SearchReport> {
    let mut report = SearchReport {
        results: Vec::new(),
        error_count: 0,
        errors: Vec::new(),
        skipped_large: 0,
        skipped_binary: 0,
        truncated: false,
        cancelled: false,
        indexed: true,
        note: None,
    };
    unsafe {
        let init: IDataInitialize = CoCreateInstance(&MSDAINITIALIZE, None, CLSCTX_INPROC_SERVER)?;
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
        let source: IDBInitialize = source.ok_or_else(windows::core::Error::empty)?.cast()?;
        source.Initialize()?;
        let session: IDBCreateCommand = source
            .cast::<IDBCreateSession>()?
            .CreateSession(None, &IDBCreateCommand::IID)?
            .cast()?;
        let command: ICommandText = session.CreateCommand(None, &ICommandText::IID)?.cast()?;
        command.SetCommandText(&DBGUID_DEFAULT, &HSTRING::from(sql))?;
        let mut rows: Option<IUnknown> = None;
        command.Execute(None, &IRowset::IID, None, None, Some(&mut rows))?;
        let rowset: IRowset = rows.ok_or_else(windows::core::Error::empty)?.cast()?;

        let accessor: IAccessor = rowset.cast()?;
        let value_size = size_of::<VARIANT>();
        let bindings: Vec<DBBINDING> = (0..COLUMNS)
            .map(|i| DBBINDING {
                iOrdinal: i + 1,
                obValue: i * value_size,
                obStatus: COLUMNS * value_size + i * size_of::<u32>(),
                dwPart: (DBPART_VALUE.0 | DBPART_STATUS.0) as u32,
                dwMemOwner: DBMEMOWNER_CLIENTOWNED.0 as u32,
                eParamIO: DBPARAMIO_NOTPARAM.0 as u32,
                cbMaxLen: value_size,
                wType: DBTYPE_VARIANT.0 as u16,
                ..Default::default()
            })
            .collect();
        let mut handle = HACCESSOR::default();
        accessor.CreateAccessor(
            DBACCESSOR_ROWDATA.0 as u32,
            COLUMNS,
            bindings.as_ptr(),
            size_of::<Row>(),
            &mut handle,
            None,
        )?;

        let mut row: Row = std::mem::zeroed();
        let mut text = vec![0u16; 32_768];
        let mut handles = [0usize; BATCH];
        loop {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let mut got = 0usize;
            let mut ptr = handles.as_mut_ptr();
            (Interface::vtable(&rowset).GetNextRows)(
                Interface::as_raw(&rowset),
                0,
                0,
                BATCH as isize,
                &mut got,
                &mut ptr as *mut *mut usize as _,
            )
            .ok()?;
            if got == 0 {
                break;
            }
            for &h in &handles[..got] {
                if rowset.GetData(h, handle, (&raw mut row).cast()).is_err() {
                    report.error_count += 1;
                    continue;
                }
                let parsed = (|| {
                    let path = row.get(0)?;
                    VariantToString(path, &mut text).ok()?;
                    let len = text.iter().position(|&c| c == 0).unwrap_or(text.len());
                    let path = PathBuf::from(String::from_utf16_lossy(&text[..len]));
                    let attrs = row
                        .get(1)
                        .and_then(|v| VariantToUInt32(v).ok())
                        .unwrap_or(0);
                    let size = row.get(2).and_then(|v| VariantToUInt64(v).ok());
                    Some((path, attrs, size))
                })();
                row.clear();
                let Some((path, attrs, size)) = parsed else {
                    continue;
                };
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
                if report.results.len() == MAX_RESULTS {
                    report.truncated = true;
                    break;
                }
                let is_dir = attrs & FILE_ATTRIBUTE_DIRECTORY != 0;
                report.results.push(SearchResult {
                    path,
                    is_dir,
                    size: if is_dir { None } else { size },
                });
            }
            let _ = rowset.ReleaseRows(
                got,
                handles.as_ptr(),
                std::ptr::null(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if report.truncated {
                break;
            }
        }
        let _ = accessor.ReleaseAccessor(handle, None);
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str, content: &str) -> SearchRequest {
        SearchRequest::new(
            r"C:\Users\it's".into(),
            name.into(),
            content.into(),
            false,
            false,
        )
        .unwrap()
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

    /// Needs the Windows Search service; run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn queries_the_live_index() {
        let home = dirs::home_dir().unwrap();
        if !service_running() || !is_indexed(&home) {
            return;
        }
        let req = SearchRequest::new(home, "*".into(), String::new(), false, false).unwrap();
        let report = run(&req, &AtomicBool::new(false)).unwrap();
        assert!(!report.results.is_empty());
    }
}
