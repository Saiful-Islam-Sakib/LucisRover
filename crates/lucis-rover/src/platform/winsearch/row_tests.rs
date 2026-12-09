use super::*;
use std::{
    ffi::c_void,
    os::windows::ffi::OsStrExt,
    sync::{Arc, Mutex, atomic::AtomicUsize},
    time::{Duration, SystemTime},
};
use windows::{
    Win32::{
        Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER},
        System::Search::{
            DB_S_ERRORSOCCURRED, DB_S_STOPLIMITREACHED, DBSTATUS_S_TRUNCATED, IAccessor_Impl,
            IDBInitialize_Impl, IRowset_Impl,
        },
    },
    core::implement,
};

fn row(path: &[u16]) -> Row {
    let mut row = Row {
        attrs: 0x20,
        size: 42,
        length: [
            std::mem::size_of_val(path),
            size_of::<u32>(),
            size_of::<u64>(),
        ],
        status: [DBSTATUS_S_OK.0 as u32; COLUMNS],
        ..Default::default()
    };
    row.path[..path.len()].copy_from_slice(path);
    row
}

#[test]
fn returned_native_utf16_is_not_replaced_with_a_different_display_path() {
    let path: Vec<u16> = r"C:\owned\"
        .encode_utf16()
        .chain([0xd800, b'x' as u16])
        .collect();
    let row = row(&path);
    let (actual, _, _) = row.parsed().unwrap();
    assert_eq!(actual, PathBuf::from(OsString::from_wide(&path)));
}

#[test]
fn failed_attributes_do_not_default_to_visible_regular_files() {
    let mut row = row(&r"C:\owned\file.txt".encode_utf16().collect::<Vec<_>>());
    row.status[1] = DBSTATUS_E_UNAVAILABLE.0 as u32;
    assert!(row.parsed().is_err());
}

#[test]
fn relative_index_paths_are_not_resolved_against_the_current_directory() {
    let row = row(&r"owned\file.txt".encode_utf16().collect::<Vec<_>>());
    assert!(row.parsed().is_err());
}

#[test]
fn malformed_columns_are_rejected_without_hiding_legitimate_null_sizes() {
    let cases: [fn(&mut Row); 8] = [
        |r| r.status[0] = DBSTATUS_S_TRUNCATED.0 as u32,
        |r| r.length[0] = 3,
        |r| r.length[0] = usize::MAX - 1,
        |r| r.path[r.length[0] / 2] = b'x' as u16,
        |r| r.path[4] = 0,
        |r| r.length[1] = 3,
        |r| r.status[2] = DBSTATUS_E_UNAVAILABLE.0 as u32,
        |r| r.length[2] = 4,
    ];
    let path: Vec<u16> = r"C:\owned\file.txt".encode_utf16().collect();
    for (i, change) in cases.into_iter().enumerate() {
        let mut row = row(&path);
        change(&mut row);
        assert!(row.parsed().is_err(), "accepted invalid column case {i}");
    }
    let mut folder = row(&path);
    folder.attrs = FILE_ATTRIBUTE_DIRECTORY;
    folder.status[2] = DBSTATUS_S_ISNULL.0 as u32;
    folder.length[2] = usize::MAX;
    let (_, attrs, size) = folder.parsed().unwrap();
    assert_eq!(attrs, FILE_ATTRIBUTE_DIRECTORY);
    assert_eq!(size, None);
    assert!(
        row(&r"C:\owned\..\file.txt".encode_utf16().collect::<Vec<_>>())
            .parsed()
            .is_err()
    );
}

#[derive(Clone)]
struct Hit {
    path: Vec<u16>,
    attrs: u32,
    size: Option<u64>,
}

impl Hit {
    fn new(path: &Path) -> Self {
        Self {
            path: path.as_os_str().encode_wide().collect(),
            attrs: 0x20,
            size: Some(42),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Column {
    value: usize,
    length: usize,
    status: usize,
    capacity: usize,
}

impl Column {
    fn bind(binding: &DBBINDING, row_bytes: usize) -> windows::core::Result<Self> {
        let fits = |offset: usize, len| offset.checked_add(len).is_some_and(|end| end <= row_bytes);
        if !fits(binding.obValue, binding.cbMaxLen)
            || !fits(binding.obLength, size_of::<usize>())
            || !fits(binding.obStatus, size_of::<u32>())
            || !binding.obLength.is_multiple_of(align_of::<usize>())
            || !binding.obStatus.is_multiple_of(align_of::<u32>())
            || binding.dwPart != (DBPART_VALUE.0 | DBPART_STATUS.0 | DBPART_LENGTH.0) as u32
        {
            return Err(E_INVALIDARG.into());
        }
        Ok(Self {
            value: binding.obValue,
            length: binding.obLength,
            status: binding.obStatus,
            capacity: binding.cbMaxLen,
        })
    }

    fn write(
        &self,
        data: *mut c_void,
        bytes: &[u8],
        length: usize,
        status: u32,
    ) -> windows::core::Result<()> {
        if data.is_null() || bytes.len() > self.capacity {
            return Err(E_POINTER.into());
        }
        // SAFETY: bind checked all offsets against the consumer's allocated row.
        // GetData receives that live row, and writes never exceed this column's
        // advertised capacity; length/status outputs have checked native alignment.
        unsafe {
            let data = data.cast::<u8>();
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), data.add(self.value), bytes.len());
            data.add(self.length).cast::<usize>().write(length);
            data.add(self.status).cast::<u32>().write(status);
        }
        Ok(())
    }
}

#[derive(Default)]
struct State {
    fail_fetch: bool,
    fail_after_first: bool,
    invalid_binding: bool,
    invalid_count: bool,
    replaced_buffer: bool,
    fail_row_release: bool,
    fail_accessor_release: bool,
    repeat: bool,
    eof_at_budget: bool,
    fetch_status: Option<HRESULT>,
    data_status: Option<HRESULT>,
    cancel_after_data: Option<Arc<AtomicBool>>,
    cancel_at_eof: Option<Arc<AtomicBool>>,
    values: Vec<Option<Hit>>,
    columns: Mutex<Option<[Column; COLUMNS]>>,
    fetched: AtomicBool,
    data_reads: AtomicUsize,
    released_rows: AtomicUsize,
    released_accessors: AtomicUsize,
}

#[implement(IRowset, IAccessor)]
struct OwnedRows {
    state: Arc<State>,
}

impl IAccessor_Impl for OwnedRows_Impl {
    fn AddRefAccessor(&self, _: HACCESSOR, _: *mut u32) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CreateAccessor(
        &self,
        _: u32,
        count: usize,
        bindings: *const DBBINDING,
        row_bytes: usize,
        accessor: *mut HACCESSOR,
        statuses: *mut u32,
    ) -> windows::core::Result<()> {
        if accessor.is_null() || count != COLUMNS || bindings.is_null() {
            return Err(E_POINTER.into());
        }
        let mut columns = [Column::default(); COLUMNS];
        for (i, column) in columns.iter_mut().enumerate() {
            // SAFETY: Our query supplies count live bindings, checked above.
            let binding = unsafe { &*bindings.add(i) };
            let expected = [DBTYPE_WSTR.0, DBTYPE_UI4.0, DBTYPE_UI8.0][i] as u16;
            if binding.iOrdinal != i + 1 || binding.wType != expected {
                return Err(E_INVALIDARG.into());
            }
            *column = Column::bind(binding, row_bytes)?;
        }
        *self.state.columns.lock().map_err(|_| E_FAIL)? = Some(columns);
        // SAFETY: Our query supplies the accessor output and, when nonnull, one
        // status location for each of its bounded column bindings.
        unsafe {
            accessor.write(HACCESSOR(1));
            if !statuses.is_null() {
                std::ptr::write_bytes(statuses, 0, count);
                if self.state.invalid_binding {
                    statuses.add(1).write(1);
                }
            }
        }
        Ok(())
    }

    fn GetBindings(
        &self,
        _: HACCESSOR,
        _: *mut u32,
        _: *mut usize,
        _: *mut *mut DBBINDING,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn ReleaseAccessor(&self, _: HACCESSOR, refs: *mut u32) -> windows::core::Result<()> {
        self.state.released_accessors.fetch_add(1, Ordering::SeqCst);
        if !refs.is_null() {
            // SAFETY: The optional native output belongs to the calling consumer.
            unsafe { refs.write(0) };
        }
        if self.state.fail_accessor_release {
            return Err(E_FAIL.into());
        }
        Ok(())
    }
}

impl IRowset_Impl for OwnedRows_Impl {
    fn AddRefRows(
        &self,
        _: usize,
        _: *const usize,
        _: *mut u32,
        _: *mut u32,
    ) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn GetData(&self, handle: usize, _: HACCESSOR, data: *mut c_void) -> windows::core::Result<()> {
        self.state.data_reads.fetch_add(1, Ordering::SeqCst);
        let hit = self
            .state
            .values
            .get(handle.checked_sub(1).ok_or(E_INVALIDARG)?)
            .and_then(Option::as_ref)
            .ok_or(E_FAIL)?;
        let columns = self
            .state
            .columns
            .lock()
            .map_err(|_| E_FAIL)?
            .ok_or(E_FAIL)?;
        let text: Vec<u8> = hit
            .path
            .iter()
            .chain([&0])
            .flat_map(|c| c.to_ne_bytes())
            .collect();
        columns[0].write(data, &text, hit.path.len() * 2, DBSTATUS_S_OK.0 as u32)?;
        columns[1].write(data, &hit.attrs.to_ne_bytes(), 4, DBSTATUS_S_OK.0 as u32)?;
        match hit.size {
            Some(size) => columns[2].write(data, &size.to_ne_bytes(), 8, DBSTATUS_S_OK.0 as u32)?,
            None => columns[2].write(data, &[], 0, DBSTATUS_S_ISNULL.0 as u32)?,
        }
        if let Some(cancel) = &self.state.cancel_after_data {
            cancel.store(true, Ordering::Release);
        }
        if let Some(status) = self.state.data_status {
            return Err(windows::core::Error::from_hresult(status));
        }
        Ok(())
    }

    fn GetNextRows(
        &self,
        _: usize,
        _: isize,
        requested: isize,
        obtained: *mut usize,
        rows: *mut *mut usize,
    ) -> windows::core::Result<()> {
        if obtained.is_null() || rows.is_null() || requested < 1 {
            return Err(E_POINTER.into());
        }
        // SAFETY: The query supplies its bounded consumer-owned handle buffer and
        // fetched-count output. No fixture writes more than the requested capacity.
        unsafe {
            obtained.write(0);
            let fetched = self.state.fetched.swap(true, Ordering::SeqCst);
            if self.state.fail_fetch || (fetched && self.state.fail_after_first) {
                return Err(E_FAIL.into());
            }
            if fetched && !self.state.repeat {
                rows.write(std::ptr::null_mut());
                if let Some(cancel) = &self.state.cancel_at_eof {
                    cancel.store(true, Ordering::Release);
                }
                // The generated trait exposes only S_OK as Ok(()). Preserve
                // EOF's nonzero success HRESULT through its native ABI wrapper.
                return Err(windows::core::Error::from_hresult(DB_S_ENDOFROWSET));
            }
            if (*rows).is_null() {
                return Err(E_POINTER.into());
            }
            let count = if self.state.repeat {
                requested as usize
            } else {
                self.state.values.len().max(1).min(requested as usize)
            };
            for i in 0..count {
                (*rows)
                    .add(i)
                    .write(if self.state.repeat { 1 } else { i + 1 });
            }
            obtained.write(if self.state.invalid_count {
                requested as usize + 1
            } else {
                count
            });
            if self.state.replaced_buffer {
                rows.write(std::ptr::dangling_mut());
            }
            if self.state.eof_at_budget
                && self.state.released_rows.load(Ordering::SeqCst) + count == MAX_NATIVE_ROWS
            {
                return Err(windows::core::Error::from_hresult(DB_S_ENDOFROWSET));
            }
        }
        if let Some(status) = self.state.fetch_status {
            return Err(windows::core::Error::from_hresult(status));
        }
        Ok(())
    }

    fn ReleaseRows(
        &self,
        count: usize,
        _: *const usize,
        _: *const u32,
        _: *mut u32,
        statuses: *mut u32,
    ) -> windows::core::Result<()> {
        self.state.released_rows.fetch_add(count, Ordering::SeqCst);
        if !statuses.is_null() {
            // SAFETY: The consumer provides one status output per released row.
            unsafe {
                std::ptr::write_bytes(statuses, 0, count);
                if self.state.fail_row_release && count != 0 {
                    statuses.write(1);
                }
            }
        }
        Ok(())
    }

    fn RestartPosition(&self, _: usize) -> windows::core::Result<()> {
        Err(E_NOTIMPL.into())
    }
}

fn request() -> SearchRequest {
    SearchRequest::new(crate::search::SearchOptions {
        root: r"C:\owned".into(),
        name_pattern: "*".into(),
        ..Default::default()
    })
    .unwrap()
}

fn rowset(state: &Arc<State>) -> IRowset {
    OwnedRows {
        state: state.clone(),
    }
    .into()
}

#[test]
fn row_fetch_failure_still_releases_the_created_accessor() {
    let state = Arc::new(State {
        fail_fetch: true,
        ..Default::default()
    });
    let rows: IRowset = OwnedRows {
        state: state.clone(),
    }
    .into();
    assert!(query_rows(&rows, &request(), &AtomicBool::new(false)).is_err());
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
    assert_eq!(state.released_rows.load(Ordering::SeqCst), 0);
}

#[test]
fn failed_row_data_keeps_an_explicit_diagnostic_and_releases_native_leases() {
    let state = Arc::new(State::default());
    let rows: IRowset = OwnedRows {
        state: state.clone(),
    }
    .into();
    let report = query_rows(&rows, &request(), &AtomicBool::new(false)).unwrap();
    assert_eq!(report.error_count, 1);
    assert!(!report.errors.is_empty());
    assert!(report.results.is_empty());
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
    assert_eq!(state.released_rows.load(Ordering::SeqCst), 1);
}

#[test]
fn actual_native_bindings_preserve_readable_siblings_and_report_failed_rows() {
    let native: Vec<u16> = r"C:\owned\"
        .encode_utf16()
        .chain([0xd801, b'x' as u16])
        .collect();
    let mut native_hit = Hit::new(Path::new(r"C:\owned\placeholder"));
    native_hit.path = native.clone();
    native_hit.attrs = FILE_ATTRIBUTE_DIRECTORY;
    native_hit.size = None;
    let state = Arc::new(State {
        values: vec![
            Some(Hit::new(Path::new(r"C:\owned\file.txt"))),
            None,
            Some(native_hit),
        ],
        ..Default::default()
    });
    let report = query_rows(&rowset(&state), &request(), &AtomicBool::new(false)).unwrap();
    assert_eq!(report.error_count, 1);
    assert_eq!(report.errors.len(), 1);
    assert_eq!(report.results.len(), 2);
    assert_eq!(report.results[0].path, Path::new(r"C:\owned\file.txt"));
    assert_eq!(report.results[0].size, Some(42));
    assert_eq!(
        report.results[1].path,
        PathBuf::from(OsString::from_wide(&native))
    );
    assert!(report.results[1].is_dir);
    assert_eq!(report.results[1].size, None);
    assert_eq!(state.released_rows.load(Ordering::SeqCst), 3);
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
}

#[test]
fn invalid_binding_counts_and_replaced_buffers_fail_before_data_reads() {
    for state in [
        State {
            invalid_binding: true,
            ..Default::default()
        },
        State {
            invalid_count: true,
            ..Default::default()
        },
        State {
            replaced_buffer: true,
            ..Default::default()
        },
    ] {
        let fetched = !state.invalid_binding;
        let state = Arc::new(state);
        let error = query_rows(&rowset(&state), &request(), &AtomicBool::new(false)).unwrap_err();
        assert!(!error.is_empty());
        assert_eq!(state.data_reads.load(Ordering::SeqCst), 0);
        assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
        assert_eq!(
            state.released_rows.load(Ordering::SeqCst),
            usize::from(fetched)
        );
    }
}

#[test]
fn fetch_warnings_late_failures_and_release_errors_keep_results_but_not_false_completion() {
    for mut state in [
        State {
            fetch_status: Some(DB_S_STOPLIMITREACHED),
            ..Default::default()
        },
        State {
            data_status: Some(DB_S_ERRORSOCCURRED),
            ..Default::default()
        },
        State {
            fail_after_first: true,
            ..Default::default()
        },
        State {
            fail_row_release: true,
            ..Default::default()
        },
        State {
            fail_accessor_release: true,
            ..Default::default()
        },
    ] {
        state.values = vec![Some(Hit::new(Path::new(r"C:\owned\file.txt")))];
        let state = Arc::new(state);
        let report = query_rows(&rowset(&state), &request(), &AtomicBool::new(false)).unwrap();
        assert_eq!(report.results.len(), 1);
        assert_eq!(report.error_count, 1, "{:?}", report.errors);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(state.released_rows.load(Ordering::SeqCst), 1);
        assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
    }
}

#[test]
fn discarded_rows_and_diagnostic_storage_are_bounded_even_without_provider_eof() {
    let mut hit = Hit::new(Path::new(r"C:\owned\hidden.txt"));
    hit.attrs = FILE_ATTRIBUTE_HIDDEN;
    for (values, eof_at_budget) in [
        (vec![Some(hit.clone())], false),
        (Vec::new(), false),
        (vec![Some(hit)], true),
    ] {
        let unreadable = values.is_empty();
        let state = Arc::new(State {
            repeat: true,
            eof_at_budget,
            values,
            ..Default::default()
        });
        let report = query_rows(&rowset(&state), &request(), &AtomicBool::new(false)).unwrap();
        assert!(report.truncated);
        assert!(report.results.is_empty());
        assert_eq!(state.data_reads.load(Ordering::SeqCst), MAX_NATIVE_ROWS);
        assert_eq!(state.released_rows.load(Ordering::SeqCst), MAX_NATIVE_ROWS);
        assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
        if unreadable {
            assert_eq!(report.error_count, MAX_NATIVE_ROWS);
            assert_eq!(report.errors.len(), MAX_REPORTED_ERRORS);
        } else {
            assert_eq!(report.error_count, 0);
        }
    }
}

#[test]
fn cancellation_stops_between_rows_and_releases_the_whole_fetched_batch() {
    let cancel = Arc::new(AtomicBool::new(false));
    let hit = Hit::new(Path::new(r"C:\owned\file.txt"));
    let state = Arc::new(State {
        values: vec![Some(hit.clone()), Some(hit)],
        cancel_after_data: Some(cancel.clone()),
        ..Default::default()
    });
    let report = query_rows(&rowset(&state), &request(), &cancel).unwrap();
    assert!(report.cancelled);
    assert_eq!(state.data_reads.load(Ordering::SeqCst), 1);
    assert_eq!(state.released_rows.load(Ordering::SeqCst), 2);
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);

    let state = Arc::new(State::default());
    assert!(
        query_rows(&rowset(&state), &request(), &cancel)
            .unwrap()
            .cancelled
    );
    assert!(!state.fetched.load(Ordering::SeqCst));
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 0);

    let cancel = Arc::new(AtomicBool::new(false));
    let state = Arc::new(State {
        values: vec![Some(Hit::new(Path::new(r"C:\owned\file.txt")))],
        cancel_at_eof: Some(cancel.clone()),
        ..Default::default()
    });
    let report = query_rows(&rowset(&state), &request(), &cancel).unwrap();
    assert!(report.cancelled);
    assert_eq!(report.results.len(), 1);
    assert_eq!(state.released_rows.load(Ordering::SeqCst), 1);
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
}

#[derive(Default)]
struct SourceState {
    close_fails: bool,
    initialized: AtomicUsize,
    closed: AtomicUsize,
}

#[implement(IDBInitialize)]
struct OwnedSource {
    state: Arc<SourceState>,
}

impl IDBInitialize_Impl for OwnedSource_Impl {
    fn Initialize(&self) -> windows::core::Result<()> {
        self.state.initialized.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn Uninitialize(&self) -> windows::core::Result<()> {
        self.state.closed.fetch_add(1, Ordering::SeqCst);
        if self.state.close_fails {
            Err(E_FAIL.into())
        } else {
            Ok(())
        }
    }
}

#[test]
fn initialized_sources_close_on_setup_failure_and_report_failed_explicit_cleanup() {
    let state = Arc::new(SourceState::default());
    let inner: IDBInitialize = OwnedSource {
        state: state.clone(),
    }
    .into();
    let result = (|| -> Result<(), String> {
        let source = Source::initialize(inner).unwrap();
        source
            .rows("owned fixture without a command interface")
            .map_err(|e| e.to_string())?;
        Ok(())
    })();
    assert!(result.is_err());
    assert_eq!(state.initialized.load(Ordering::SeqCst), 1);
    assert_eq!(state.closed.load(Ordering::SeqCst), 1);

    let state = Arc::new(SourceState {
        close_fails: true,
        ..Default::default()
    });
    let inner: IDBInitialize = OwnedSource {
        state: state.clone(),
    }
    .into();
    let mut source = Source::initialize(inner).unwrap();
    let report = finish_report(Ok(SearchReport::default()), source.close()).unwrap();
    assert_eq!(report.error_count, 1);
    assert!(report.errors[0].contains("uninitialize"));
    drop(source);
    assert_eq!(state.closed.load(Ordering::SeqCst), 1);
}

struct Files {
    root: PathBuf,
    paths: Vec<PathBuf>,
}

impl Files {
    fn new() -> Self {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "lucis-winsearch-rows-{}-{unique}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        Self {
            root,
            paths: Vec::new(),
        }
    }

    fn write(&mut self, name: &str, data: &[u8], modified: SystemTime) -> PathBuf {
        let path = self.root.join(name);
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lucis_rover_platform::fs::os_path(&path))
            .unwrap();
        self.paths.push(path.clone());
        use std::io::Write;
        (&file).write_all(data).unwrap();
        file.set_modified(modified).unwrap();
        path
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        for path in &self.paths {
            if let Err(error) = std::fs::remove_file(lucis_rover_platform::fs::os_path(path)) {
                eprintln!("Couldn't clean owned fixture {}: {error}", path.display());
            }
        }
        if let Err(error) = std::fs::remove_dir(&self.root) {
            eprintln!(
                "Couldn't clean owned fixture {}: {error}",
                self.root.display()
            );
        }
    }
}

#[test]
fn date_filters_read_literal_native_files_and_report_missing_metadata() {
    let mut files = Files::new();
    let earlier = SystemTime::UNIX_EPOCH + Duration::from_secs(3_600);
    let later = earlier + Duration::from_secs(3_600);
    let literal = files.write("date.txt. ", b"literal bytes", later);
    let alias = files.write("date.txt", b"ordinary alias", earlier);
    let state = Arc::new(State {
        values: vec![
            Some(Hit::new(&literal)),
            Some(Hit::new(&files.root.join("missing.txt"))),
            Some(Hit::new(&alias)),
        ],
        ..Default::default()
    });
    let mut request = request();
    request.modified = (Some(later), Some(later + Duration::from_secs(1)));
    let report = query_rows(&rowset(&state), &request, &AtomicBool::new(false)).unwrap();
    assert_eq!(report.results.len(), 1);
    assert_eq!(report.results[0].path, literal);
    assert_eq!(report.error_count, 1);
    assert!(report.errors[0].contains("missing.txt"));
    assert_eq!(state.released_rows.load(Ordering::SeqCst), 3);
    assert_eq!(state.released_accessors.load(Ordering::SeqCst), 1);
    assert_eq!(
        std::fs::read(lucis_rover_platform::fs::os_path(&literal)).unwrap(),
        b"literal bytes"
    );
    assert_eq!(std::fs::read(alias).unwrap(), b"ordinary alias");
    let root = files.root.clone();
    drop(files);
    assert!(!root.try_exists().unwrap());
}
