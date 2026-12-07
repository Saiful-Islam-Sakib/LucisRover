//! Operation-correlated native recycle receipts; never guess success from missing paths.

use lucis_rover_core::tasks::CancelToken;
use lucis_rover_ops::{
    osfs,
    platform::{TrashError, TrashReceipt, TrashResult},
    step::Ticket,
};
use std::{
    collections::{HashMap, HashSet},
    ffi::OsString,
    io,
    marker::PhantomData,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Component, Path, PathBuf, Prefix},
    rc::Rc,
    sync::{Arc, Mutex, MutexGuard},
};
use windows::{
    Win32::{
        Foundation::{E_ABORT, E_FAIL},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            CoTaskMemFree, CoUninitialize,
        },
        UI::Shell::{
            FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FOF_WANTNUKEWARNING,
            FOFX_EARLYFAILURE, FOFX_RECYCLEONDELETE, FileOperation, IFileOperation,
            IFileOperationProgressSink, IFileOperationProgressSink_Impl, IShellItem,
            SHCreateItemFromParsingName, SIGDN_FILESYSPATH,
        },
    },
    core::{HRESULT, PCWSTR, Ref, implement},
};

use super::{
    winops::{io_error, long_path, read_info_file, recycle_directly},
    wstr::wide,
};

fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "cancelled")
}

pub(super) fn trash(paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
    trash_prepared(
        prepare(paths, cancel, long_path)?,
        cancel,
        recycle_directly,
        shell_trash,
    )
}

fn prepare(
    paths: &[PathBuf],
    cancel: &CancelToken,
    mut expand: impl FnMut(&Path) -> PathBuf,
) -> Result<Vec<(PathBuf, PathBuf)>, TrashError> {
    let mut prepared = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        if cancel.is_cancelled() {
            return Err(TrashError::new(path.clone(), cancelled()));
        }
        if path.as_os_str().encode_wide().any(|unit| unit == 0) {
            return Err(TrashError::new(
                path.clone(),
                io::Error::new(io::ErrorKind::InvalidInput, "a path contains a NUL"),
            ));
        }
        if seen.insert(path.clone()) {
            prepared.push((path.clone(), expand(path)));
        }
    }
    Ok(prepared)
}

fn trash_prepared(
    paths: Vec<(PathBuf, PathBuf)>,
    cancel: &CancelToken,
    mut direct: impl FnMut(&Path, &CancelToken) -> io::Result<Ticket>,
    shell: impl FnOnce(&[(PathBuf, PathBuf)], &CancelToken) -> TrashResult,
) -> TrashResult {
    let mut receipts = Vec::new();
    let mut ordinary = Vec::new();
    for (requested, native) in paths {
        let extended = matches!(
            native.components().next(),
            Some(Component::Prefix(prefix))
                if matches!(
                    prefix.kind(),
                    Prefix::Verbatim(_) | Prefix::VerbatimDisk(_) | Prefix::VerbatimUNC(_, _)
                )
        );
        if extended
            || matches!(
                lucis_rover_core::path::os_path(&native),
                std::borrow::Cow::Owned(_)
            )
        {
            let result = if cancel.is_cancelled() {
                Err(cancelled())
            } else {
                direct(&native, cancel)
            };
            match result {
                Ok(ticket) => receipts.push(TrashReceipt {
                    requested,
                    ticket,
                    complete: true,
                }),
                Err(error) => {
                    let mut failure = TrashError::new(requested, error);
                    failure.receipts = receipts;
                    return Err(failure);
                }
            }
        } else {
            ordinary.push((requested, native));
        }
    }
    if ordinary.is_empty() {
        return Ok(receipts);
    }
    match shell(&ordinary, cancel) {
        Ok(mut confirmed) => {
            receipts.append(&mut confirmed);
            Ok(receipts)
        }
        Err(mut error) => {
            receipts.append(&mut error.receipts);
            error.receipts = receipts;
            Err(error)
        }
    }
}

struct Apartment {
    _thread: PhantomData<Rc<()>>,
}

impl Apartment {
    fn new() -> io::Result<Self> {
        // SAFETY: initializes only the calling worker's apartment; Drop balances success/S_FALSE.
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
            .ok()
            .map_err(io_error)?;
        Ok(Self {
            _thread: PhantomData,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: this guard exists only after a successful initialization on this same thread.
        unsafe { CoUninitialize() };
    }
}

fn shell_item(path: &Path) -> io::Result<IShellItem> {
    let name = wide(path);
    // SAFETY: name is live and NUL-terminated; the returned interface owns its native reference.
    unsafe { SHCreateItemFromParsingName(PCWSTR(name.as_ptr()), None) }.map_err(io_error)
}

fn item_path(item: &IShellItem) -> io::Result<PathBuf> {
    // SAFETY: the live shell interface returns an owned, task-allocated filesystem name.
    let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH) }.map_err(io_error)?;
    if name.is_null() {
        return Err(io::Error::other("the shell returned no filesystem name"));
    }
    // SAFETY: GetDisplayName supplies a NUL-terminated UTF-16 buffer; retain its raw units.
    let path = PathBuf::from(unsafe { OsString::from_wide(name.as_wide()) });
    // SAFETY: release exactly the buffer allocated by GetDisplayName, after copying its contents.
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    Ok(osfs::plain(path))
}

fn paired_path(path: &Path, from: u16, to: u16) -> io::Result<PathBuf> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::other("unexpected Recycle Bin entry"))?;
    let mut units: Vec<u16> = name.encode_wide().collect();
    if units.len() < 3 || units[0] != u16::from(b'$') || units[1] != from {
        return Err(io::Error::other("unexpected Recycle Bin entry"));
    }
    units[1] = to;
    Ok(path.with_file_name(OsString::from_wide(&units)))
}

pub(super) fn data_path(info: &Path) -> io::Result<PathBuf> {
    paired_path(info, u16::from(b'I'), u16::from(b'R'))
}

fn ticket_for(source: &Path, recycled: &Path) -> io::Result<Ticket> {
    let handle = paired_path(recycled, u16::from(b'R'), u16::from(b'I'))?;
    let (original, _) = read_info_file(&handle).map_err(|error| {
        io::Error::new(
            error.kind(),
            format!(
                "the reported Bin item \"{}\" couldn't be verified: {error}",
                recycled.display()
            ),
        )
    })?;
    if osfs::plain(original.clone()) != source {
        return Err(io::Error::other(
            "the new Recycle Bin entry doesn't identify the deleted item",
        ));
    }
    Ok(Ticket { original, handle })
}

// The shell may still hold its metadata writer during a callback. Verify after native exit.
struct Candidate {
    source: PathBuf,
    recycled: PathBuf,
    complete: bool,
}

#[derive(Default)]
struct Status {
    candidates: Vec<Candidate>,
    handles: HashMap<PathBuf, usize>,
    started: bool,
    finished: bool,
    uncertain: bool,
    error: Option<io::Error>,
}

struct Pending {
    requested: PathBuf,
    source: PathBuf,
    directory: bool,
    status: Arc<Mutex<Status>>,
    _item: IShellItem,
    _sink: IFileOperationProgressSink,
}

fn shell_trash(paths: &[(PathBuf, PathBuf)], cancel: &CancelToken) -> TrashResult {
    let Some((first, _)) = paths.first() else {
        return Ok(Vec::new());
    };
    if cancel.is_cancelled() {
        return Err(TrashError::new(first.clone(), cancelled()));
    }
    let _apartment = Apartment::new().map_err(|e| TrashError::new(first.clone(), e))?;
    // SAFETY: COM is initialized here, with no aggregation; the interface owns its reference.
    let operation: IFileOperation =
        unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER) }
            .map_err(|e| TrashError::new(first.clone(), io_error(e)))?;
    // SAFETY: the operation is live in this apartment; these flags preserve warnings, not elevation.
    unsafe {
        operation.SetOperationFlags(
            FOF_ALLOWUNDO
                | FOFX_RECYCLEONDELETE
                | FOFX_EARLYFAILURE
                | FOF_NOCONFIRMATION
                | FOF_NOERRORUI
                | FOF_SILENT
                | FOF_WANTNUKEWARNING,
        )
    }
    .map_err(|e| TrashError::new(first.clone(), io_error(e)))?;
    let mut pending = Vec::new();
    for (requested, native) in paths {
        if cancel.is_cancelled() {
            return Err(TrashError::new(requested.clone(), cancelled()));
        }
        let item = shell_item(native).map_err(|e| TrashError::new(requested.clone(), e))?;
        let expected = item_path(&item).map_err(|e| TrashError::new(requested.clone(), e))?;
        let directory = osfs::symlink_metadata(native)
            .map_err(|e| TrashError::new(requested.clone(), e))?
            .is_dir();
        let status = Arc::new(Mutex::new(Status::default()));
        let sink: IFileOperationProgressSink = Sink {
            expected: expected.clone(),
            status: status.clone(),
            cancel: cancel.clone(),
        }
        .into();
        // SAFETY: this only queues deletion. Both interfaces remain owned until PerformOperations exits.
        unsafe { operation.DeleteItem(&item, &sink) }
            .map_err(|e| TrashError::new(requested.clone(), io_error(e)))?;
        pending.push(Pending {
            requested: requested.clone(),
            source: expected,
            directory,
            status,
            _item: item,
            _sink: sink,
        });
    }
    if cancel.is_cancelled() {
        return Err(TrashError::new(first.clone(), cancelled()));
    }
    // SAFETY: all queued interfaces and callback state stay live throughout this synchronous call.
    let performed = unsafe { operation.PerformOperations() }.map_err(io_error);
    // SAFETY: query the same live operation after execution; an HRESULT alone doesn't report aborts.
    let aborted = unsafe { operation.GetAnyOperationsAborted() }
        .map(|value| value.as_bool())
        .map_err(io_error);
    drop(operation);
    collect(pending, performed, aborted)
}

fn collect(
    pending: Vec<Pending>,
    performed: io::Result<()>,
    aborted: io::Result<bool>,
) -> TrashResult {
    let successful = performed.is_ok() && matches!(aborted, Ok(false));
    let mut receipts = Vec::new();
    let mut uncertain = Vec::new();
    let mut incomplete = Vec::new();
    let mut error = None;
    let last = pending
        .last()
        .map(|p| p.requested.clone())
        .unwrap_or_default();
    for item in pending {
        let mut status = match item.status.lock() {
            Ok(mut guard) => std::mem::take(&mut *guard),
            Err(poison) => {
                let mut guard = poison.into_inner();
                guard.uncertain = true;
                guard.error = Some(io::Error::other("native recycle progress was poisoned"));
                std::mem::take(&mut *guard)
            }
        };
        let mut complete = false;
        let has_candidates = !status.candidates.is_empty();
        let mut verification_failed = false;
        for candidate in status.candidates {
            match ticket_for(&candidate.source, &candidate.recycled) {
                Ok(ticket) => {
                    complete |= candidate.complete;
                    receipts.push(TrashReceipt {
                        requested: item.requested.clone(),
                        ticket,
                        complete: candidate.complete,
                    });
                }
                Err(failure) => {
                    status.uncertain = true;
                    if !verification_failed {
                        status.error = Some(match status.error.take() {
                            Some(previous) => io::Error::new(
                                previous.kind(),
                                format!("{previous}; receipt verification also failed: {failure}"),
                            ),
                            None => failure,
                        });
                        verification_failed = true;
                    }
                }
            }
        }
        if status.uncertain
            || (!complete
                && ((status.started && !status.finished)
                    || has_candidates
                    || (item.directory && status.started)
                    || (successful && !status.finished)))
        {
            uncertain.push(item.requested.clone());
            if item.source != item.requested {
                uncertain.push(item.source.clone());
            }
        }
        if !complete {
            incomplete.push(item.requested.clone());
        }
        if let Some(failure) = status.error.take()
            && error.is_none()
        {
            error = Some(TrashError::new(item.requested, failure));
        }
    }
    let failure_path = incomplete.first().cloned().unwrap_or(last);
    if let Err(failure) = performed
        && error.is_none()
    {
        error = Some(TrashError::new(failure_path.clone(), failure));
    }
    match aborted {
        Err(failure) if error.is_none() => {
            error = Some(TrashError::new(failure_path.clone(), failure));
        }
        Ok(true) if error.is_none() => {
            error = Some(TrashError::new(failure_path.clone(), cancelled()));
        }
        _ => {}
    }
    if !incomplete.is_empty() && error.is_none() {
        error = Some(TrashError::new(
            failure_path,
            io::Error::other("the native operation ended without a receipt for every request"),
        ));
    }
    if let Some(mut error) = error {
        error.receipts = receipts;
        error.uncertain = uncertain;
        Err(error)
    } else {
        Ok(receipts)
    }
}

#[implement(IFileOperationProgressSink)]
struct Sink {
    expected: PathBuf,
    status: Arc<Mutex<Status>>,
    cancel: CancelToken,
}

impl Sink {
    fn lock(&self) -> windows::core::Result<MutexGuard<'_, Status>> {
        match self.status.lock() {
            Ok(guard) => Ok(guard),
            Err(poison) => {
                let mut guard = poison.into_inner();
                guard.uncertain = true;
                guard.error = Some(io::Error::other("native recycle progress was poisoned"));
                Err(E_FAIL.into())
            }
        }
    }

    fn fail(&self, error: io::Error, uncertain: bool) -> windows::core::Result<()> {
        let abort = error.kind() == io::ErrorKind::Interrupted;
        let mut status = self.lock()?;
        status.uncertain |= uncertain;
        status.error.get_or_insert(error);
        Err(if abort { E_ABORT } else { E_FAIL }.into())
    }

    fn checkpoint(&self) -> windows::core::Result<()> {
        if self.cancel.is_cancelled() {
            self.fail(cancelled(), false)
        } else {
            Ok(())
        }
    }

    fn source(&self, item: Ref<IShellItem>) -> io::Result<PathBuf> {
        let source = item_path(
            item.as_ref()
                .ok_or_else(|| io::Error::other("native deletion supplied no source item"))?,
        )?;
        if source != self.expected && !source.starts_with(&self.expected) {
            return Err(io::Error::other(
                "native deletion reported an item outside its requested source",
            ));
        }
        Ok(source)
    }

    fn entry(&self, source: PathBuf, recycled: PathBuf) -> io::Result<(PathBuf, PathBuf)> {
        let relative = source
            .strip_prefix(&self.expected)
            .map_err(|error| io::Error::other(error.to_string()))?;
        if !relative.as_os_str().is_empty() && recycled.ends_with(relative) {
            let depth = relative.components().count();
            if let Some(root) = recycled.ancestors().nth(depth)
                && root.file_name().is_some_and(|name| {
                    let mut units = name.encode_wide();
                    units.next() == Some(u16::from(b'$'))
                        && units.next() == Some(u16::from(b'R'))
                        && units.next().is_some()
                })
            {
                return Ok((self.expected.clone(), root.to_path_buf()));
            }
        }
        paired_path(&recycled, u16::from(b'R'), u16::from(b'I'))?;
        Ok((source, recycled))
    }

    fn post(
        &self,
        item: Ref<IShellItem>,
        deleted: HRESULT,
        created: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        let source = match self.source(item) {
            Ok(source) => source,
            Err(error) => return self.fail(error, true),
        };
        let root = source == self.expected;
        if root {
            self.lock()?.finished = true;
        }
        let result = deleted.ok().map_err(io_error);
        if let Some(created) = created.as_ref() {
            let (source, recycled) =
                match item_path(created).and_then(|path| self.entry(source, path)) {
                    Ok(entry) => entry,
                    Err(error) => return self.fail(error, true),
                };
            let mut status = self.lock()?;
            let complete = root && result.is_ok();
            if let Some(index) = status.handles.get(&recycled).copied() {
                let Some(candidate) = status.candidates.get_mut(index) else {
                    drop(status);
                    return self.fail(io::Error::other("invalid native receipt index"), true);
                };
                if candidate.source != source {
                    drop(status);
                    return self.fail(
                        io::Error::other("a native Bin item identified different source paths"),
                        true,
                    );
                }
                candidate.complete |= complete;
            } else {
                let index = status.candidates.len();
                status.handles.insert(recycled.clone(), index);
                status.candidates.push(Candidate {
                    source,
                    recycled,
                    complete,
                });
            }
            status.uncertain |= result.is_err();
        } else if result.is_ok() {
            return self.fail(
                io::Error::other(
                    "Windows deleted the item without a recoverable Recycle Bin entry",
                ),
                true,
            );
        }
        if let Err(error) = result {
            return self.fail(error, false);
        }
        self.checkpoint()
    }
}

impl IFileOperationProgressSink_Impl for Sink_Impl {
    fn StartOperations(&self) -> windows::core::Result<()> {
        self.checkpoint()
    }

    fn FinishOperations(&self, _: HRESULT) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreDeleteItem(&self, _: u32, item: Ref<IShellItem>) -> windows::core::Result<()> {
        self.checkpoint()?;
        if let Err(error) = self.source(item) {
            return self.fail(error, false);
        }
        self.lock()?.started = true;
        Ok(())
    }

    fn PostDeleteItem(
        &self,
        _: u32,
        item: Ref<IShellItem>,
        deleted: HRESULT,
        created: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        self.post(item, deleted, created)
    }

    fn UpdateProgress(&self, _: u32, _: u32) -> windows::core::Result<()> {
        self.checkpoint()
    }

    fn PreRenameItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostRenameItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostMoveItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostCopyItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn PreNewItem(&self, _: u32, _: Ref<IShellItem>, _: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn PostNewItem(
        &self,
        _: u32,
        _: Ref<IShellItem>,
        _: &PCWSTR,
        _: &PCWSTR,
        _: u32,
        _: HRESULT,
        _: Ref<IShellItem>,
    ) -> windows::core::Result<()> {
        Ok(())
    }

    fn ResetTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn PauseTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }

    fn ResumeTimer(&self) -> windows::core::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::winops::info_file_bytes;
    use super::*;
    use std::{fs, time::SystemTime};
    use windows::Win32::Foundation::S_OK;

    fn ticket(path: &Path) -> Ticket {
        Ticket {
            original: path.to_path_buf(),
            handle: path.with_file_name("$Ifake"),
        }
    }

    fn pending(path: &Path, cancel: &CancelToken) -> Pending {
        pending_as(path, path, cancel)
    }

    fn pending_as(path: &Path, requested: &Path, cancel: &CancelToken) -> Pending {
        let item = shell_item(path).unwrap();
        let expected = item_path(&item).unwrap();
        let status = Arc::new(Mutex::new(Status::default()));
        let sink: IFileOperationProgressSink = Sink {
            expected: expected.clone(),
            status: status.clone(),
            cancel: cancel.clone(),
        }
        .into();
        // SAFETY: dispatches our Rust sink with a live owned filesystem item, without deleting it.
        unsafe { sink.PreDeleteItem(0, &item) }.unwrap();
        Pending {
            requested: requested.to_path_buf(),
            source: expected,
            directory: osfs::symlink_metadata(path).unwrap().is_dir(),
            status,
            _item: item,
            _sink: sink,
        }
    }

    fn recycle_owned(item: &IShellItem, source: &Path, data: &Path) -> IShellItem {
        let original = item_path(item).unwrap();
        let size = osfs::symlink_metadata(source).unwrap().len();
        osfs::rename(source, data).unwrap();
        osfs::write(
            &paired_path(data, u16::from(b'R'), u16::from(b'I')).unwrap(),
            info_file_bytes(&original, size, SystemTime::now()),
        )
        .unwrap();
        shell_item(data).unwrap()
    }

    fn post(
        pending: &Pending,
        result: HRESULT,
        created: Option<&IShellItem>,
    ) -> windows::core::Result<()> {
        // SAFETY: only invokes our informational callback; all supplied COM references stay live.
        unsafe {
            pending
                ._sink
                .PostDeleteItem(0, &pending._item, result, created)
        }
    }

    #[test]
    fn nul_paths_are_rejected_before_any_native_expansion_or_operation() {
        let path = PathBuf::from(OsString::from_wide(
            &r"C:\owned"
                .encode_utf16()
                .chain([0, u16::from(b'x')])
                .collect::<Vec<_>>(),
        ));
        let error = prepare(std::slice::from_ref(&path), &CancelToken::default(), |_| {
            panic!("native expansion must not receive a truncated name")
        })
        .unwrap_err();
        assert_eq!(error.path, path);
        assert_eq!(error.error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.receipts.is_empty());
    }

    #[test]
    fn generic_extended_volume_paths_use_the_direct_adapter() {
        let path = PathBuf::from(r"\\?\Volume{01234567-89ab-cdef-0123-456789abcdef}\source.txt");
        let receipts = trash_prepared(
            vec![(path.clone(), path.clone())],
            &CancelToken::default(),
            |path, _| Ok(ticket(path)),
            |_, _| panic!("the shell must not receive a generic extended volume namespace"),
        )
        .unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].requested, path);
    }

    #[test]
    fn prior_direct_receipts_survive_later_direct_error_or_cancellation() {
        for cancellation in [false, true] {
            let cancel = CancelToken::default();
            let requested = PathBuf::from(r"C:\requested-alias");
            let mut calls = 0;
            let error = trash_prepared(
                vec![
                    (requested.clone(), PathBuf::from(r"C:\CON")),
                    (PathBuf::from(r"C:\next"), PathBuf::from(r"C:\NUL")),
                ],
                &cancel,
                |path, cancel| {
                    calls += 1;
                    if calls == 1 {
                        if cancellation {
                            cancel.cancel();
                        }
                        Ok(ticket(path))
                    } else {
                        Err(io::Error::other("next direct operation failed"))
                    }
                },
                |_, _| panic!("special paths must not invoke the native shell"),
            )
            .unwrap_err();
            assert_eq!(error.receipts.len(), 1);
            assert_eq!(error.receipts[0].requested, requested);
            assert_eq!(error.receipts[0].ticket.original, Path::new(r"C:\CON"));
            assert_eq!(calls, if cancellation { 1 } else { 2 });
            assert_eq!(
                error.error.kind(),
                if cancellation {
                    io::ErrorKind::Interrupted
                } else {
                    io::ErrorKind::Other
                }
            );
        }
    }

    #[test]
    fn prior_direct_receipts_survive_partial_native_shell_failure() {
        let direct = PathBuf::from(r"C:\CON");
        let first = PathBuf::from(r"C:\ordinary.txt");
        let last = PathBuf::from(r"C:\failed.txt");
        let error = trash_prepared(
            vec![
                (direct.clone(), direct.clone()),
                (first.clone(), first.clone()),
                (last.clone(), last.clone()),
            ],
            &CancelToken::default(),
            |path, _| Ok(ticket(path)),
            |paths, _| {
                assert_eq!(paths.len(), 2);
                let mut error = TrashError::new(last.clone(), io::Error::other("native failure"));
                error.receipts.push(TrashReceipt {
                    requested: first.clone(),
                    ticket: ticket(&first),
                    complete: true,
                });
                Err(error)
            },
        )
        .unwrap_err();
        assert_eq!(error.path, last);
        assert_eq!(
            error
                .receipts
                .iter()
                .map(|receipt| &receipt.requested)
                .collect::<Vec<_>>(),
            vec![&direct, &first]
        );
    }

    #[test]
    fn callback_uses_its_created_item_not_a_newer_matching_record() {
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-correlated");
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"correct original").unwrap();
        let cancel = CancelToken::default();
        let alias = temp.0.join("requested-short-alias.txt");
        let request = pending_as(&source, &alias, &cancel);
        let data = temp.0.join("$RCORRECT.txt");
        let created = recycle_owned(&request._item, &source, &data);
        let info = paired_path(&data, u16::from(b'R'), u16::from(b'I')).unwrap();
        let original = read_info_file(&info).unwrap().0;
        let foreign = temp.0.join("$IFOREIGN.txt");
        osfs::write(&foreign, info_file_bytes(&original, 1, SystemTime::now())).unwrap();
        osfs::write(temp.0.join("$RFOREIGN.txt").as_path(), b"other operation").unwrap();
        fs::File::options()
            .write(true)
            .open(&foreign)
            .unwrap()
            .set_modified(SystemTime::now() + std::time::Duration::from_secs(3600))
            .unwrap();
        post(&request, S_OK, Some(&created)).unwrap();
        let receipts = collect(vec![request], Ok(()), Ok(false)).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(receipts[0].requested, alias);
        assert_eq!(
            receipts[0].ticket.handle,
            paired_path(
                &item_path(&created).unwrap(),
                u16::from(b'R'),
                u16::from(b'I')
            )
            .unwrap()
        );
        assert_eq!(
            osfs::read(&data_path(&receipts[0].ticket.handle).unwrap()).unwrap(),
            b"correct original"
        );
        assert!(receipts[0].complete);
    }

    #[test]
    fn missing_or_mismatched_metadata_keeps_prior_callback_receipts() {
        for missing in [false, true] {
            let _apartment = Apartment::new().unwrap();
            let temp = crate::archive::tests::Temp::new("owned-callback-partial");
            let first = temp.0.join("first.txt");
            let next = temp.0.join("next.txt");
            osfs::write(&first, b"first").unwrap();
            osfs::write(&next, b"next").unwrap();
            let cancel = CancelToken::default();
            let first_request = pending(&first, &cancel);
            let next_request = pending(&next, &cancel);
            let native_next = item_path(&next_request._item).unwrap();
            let first_data = temp.0.join("$RFIRST.txt");
            let next_data = temp.0.join("$RNEXT.txt");
            let first_created = recycle_owned(&first_request._item, &first, &first_data);
            post(&first_request, S_OK, Some(&first_created)).unwrap();
            let next_created = recycle_owned(&next_request._item, &next, &next_data);
            let next_info = paired_path(&next_data, u16::from(b'R'), u16::from(b'I')).unwrap();
            if missing {
                osfs::remove_file(&next_info).unwrap();
            } else {
                osfs::write(&next_info, info_file_bytes(&first, 1, SystemTime::now())).unwrap();
            }
            post(&next_request, S_OK, Some(&next_created)).unwrap();
            let error = collect(
                vec![first_request, next_request],
                Err(io::Error::other("the native operation stopped")),
                Ok(true),
            )
            .unwrap_err();
            assert_eq!(error.path, next);
            assert!(error.uncertain.contains(&next));
            assert!(error.uncertain.contains(&native_next));
            assert_eq!(error.receipts.len(), 1);
            assert_eq!(
                osfs::read(&data_path(&error.receipts[0].ticket.handle).unwrap()).unwrap(),
                b"first"
            );
        }
    }

    #[test]
    fn uncertain_requests_keep_native_aliases_for_related_scan_roots() {
        use crate::services::scan_receipts::{Recycled, ScanUpdate};
        for mutated in [false, true] {
            let _apartment = Apartment::new().unwrap();
            let temp = crate::archive::tests::Temp::new("owned-callback-uncertain-alias");
            let root = temp.0.join("expanded-directory");
            osfs::create_dir(&root).unwrap();
            let source = root.join("source.txt");
            osfs::write(&source, b"source").unwrap();
            let requested = temp.0.join(r"SHORT~1\source.txt");
            let request = pending_as(&source, &requested, &CancelToken::default());
            let native = item_path(&request._item).unwrap();
            if mutated {
                let data = temp.0.join("$RALIAS.txt");
                let created = recycle_owned(&request._item, &source, &data);
                osfs::remove_file(&paired_path(&data, u16::from(b'R'), u16::from(b'I')).unwrap())
                    .unwrap();
                post(&request, S_OK, Some(&created)).unwrap();
            }
            let error = collect(
                vec![request],
                Err(io::Error::other("the owned operation stopped")),
                Ok(true),
            )
            .unwrap_err();
            assert!(error.receipts.is_empty());
            assert!(error.uncertain.contains(&requested));
            assert!(error.uncertain.contains(&native));
            assert_eq!(
                Recycled::default()
                    .with_uncertain(error.uncertain)
                    .update_for(&[native.parent().unwrap().to_path_buf()], Some(7), Some(7)),
                ScanUpdate::Rescan
            );
        }
    }

    #[test]
    fn callback_retains_a_candidate_while_the_owned_metadata_writer_is_still_open() {
        use std::os::windows::fs::OpenOptionsExt;
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-writer");
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"source").unwrap();
        let cancel = CancelToken::default();
        let request = pending(&source, &cancel);
        let data = temp.0.join("$RWRITER.txt");
        let created = recycle_owned(&request._item, &source, &data);
        let info = paired_path(&data, u16::from(b'R'), u16::from(b'I')).unwrap();
        let writer = fs::File::options()
            .write(true)
            .share_mode(0)
            .open(&info)
            .unwrap();
        post(&request, S_OK, Some(&created)).unwrap();
        drop(writer);
        let receipts = collect(vec![request], Ok(()), Ok(false)).unwrap();
        assert_eq!(receipts.len(), 1);
        assert_eq!(
            osfs::read(&data_path(&receipts[0].ticket.handle).unwrap()).unwrap(),
            b"source"
        );
    }

    #[test]
    fn nested_child_callbacks_share_the_containing_bin_entry_and_wait_for_root_completion() {
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-nested");
        let source = temp.0.join("source");
        osfs::create_dir(&source).unwrap();
        let child = source.join("child.txt");
        osfs::write(&child, b"child").unwrap();
        let cancel = CancelToken::default();
        let request = pending(&source, &cancel);
        let child_item = shell_item(&child).unwrap();
        let data = temp.0.join("$RNESTED");
        let created_root = recycle_owned(&request._item, &source, &data);
        let created_child = shell_item(&data.join("child.txt")).unwrap();
        // SAFETY: only dispatches our Rust sink with live owned original/new descendant references.
        unsafe {
            request
                ._sink
                .PostDeleteItem(0, &child_item, S_OK, &created_child)
        }
        .unwrap();
        assert!(!request.status.lock().unwrap().candidates[0].complete);
        post(&request, S_OK, Some(&created_root)).unwrap();
        let receipts = collect(vec![request], Ok(()), Ok(false)).unwrap();
        assert_eq!(receipts.len(), 1);
        assert!(receipts[0].complete);
        assert_eq!(receipts[0].ticket.original.file_name(), source.file_name());
        assert_eq!(
            osfs::read(
                &data_path(&receipts[0].ticket.handle)
                    .unwrap()
                    .join("child.txt")
            )
            .unwrap(),
            b"child"
        );
    }

    #[test]
    fn a_descendant_receipt_does_not_confirm_recycling_the_requested_folder() {
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-descendant");
        let root = temp.0.join("folder");
        osfs::create_dir(&root).unwrap();
        let child = root.join("child.txt");
        let remaining = root.join("remaining.txt");
        osfs::write(&child, b"child").unwrap();
        osfs::write(&remaining, b"remaining").unwrap();
        let cancel = CancelToken::default();
        let request = pending(&root, &cancel);
        let native_root = item_path(&request._item).unwrap();
        let child_item = shell_item(&child).unwrap();
        let data = temp.0.join("$RCHILD.txt");
        let created = recycle_owned(&child_item, &child, &data);
        // SAFETY: dispatches our Rust callback for an owned descendant and its owned fake-bin item.
        unsafe { request._sink.PostDeleteItem(0, &child_item, S_OK, &created) }.unwrap();
        assert!(post(&request, E_FAIL, None).is_err());
        let error = collect(
            vec![request],
            Err(io::Error::other("folder operation failed")),
            Ok(true),
        )
        .unwrap_err();
        assert!(error.uncertain.contains(&root));
        assert!(error.uncertain.contains(&native_root));
        assert_eq!(error.receipts.len(), 1);
        assert_eq!(error.receipts[0].requested, root);
        assert_eq!(
            error.receipts[0].ticket.original.file_name(),
            child.file_name()
        );
        assert!(!error.receipts[0].complete);
        assert!(remaining.exists() && !child.exists());
    }

    #[test]
    fn cancellation_after_mutation_keeps_the_confirmed_callback_receipt() {
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-cancel");
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"saved in fake bin").unwrap();
        let cancel = CancelToken::default();
        let request = pending(&source, &cancel);
        let created = recycle_owned(&request._item, &source, &temp.0.join("$RCANCEL.txt"));
        cancel.cancel();
        assert!(post(&request, S_OK, Some(&created)).is_err());
        let error = collect(vec![request], Err(cancelled()), Ok(true)).unwrap_err();
        assert_eq!(error.error.kind(), io::ErrorKind::Interrupted);
        assert!(error.uncertain.is_empty());
        assert_eq!(error.receipts.len(), 1);
        assert!(error.receipts[0].complete);
        assert_eq!(
            osfs::read(&data_path(&error.receipts[0].ticket.handle).unwrap()).unwrap(),
            b"saved in fake bin"
        );
    }

    #[test]
    fn permanent_deletion_never_fabricates_a_restore_ticket() {
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-no-bin");
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"owned file").unwrap();
        let cancel = CancelToken::default();
        let request = pending(&source, &cancel);
        let native = item_path(&request._item).unwrap();
        osfs::remove_file(&source).unwrap();
        assert!(post(&request, S_OK, None).is_err());
        let error = collect(vec![request], Ok(()), Ok(true)).unwrap_err();
        assert!(error.uncertain.contains(&source));
        assert!(error.uncertain.contains(&native));
        assert!(error.receipts.is_empty());
        assert!(error.error.to_string().contains("without a recoverable"));
    }

    #[test]
    fn native_copy_engine_errors_preserve_cancel_and_lock_recovery_categories() {
        use windows::Win32::UI::Shell::{
            COPYENGINE_E_SHARING_VIOLATION_SRC, COPYENGINE_E_USER_CANCELLED,
        };
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-engine-error");
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"unchanged").unwrap();
        let cancel = CancelToken::default();
        for result in [
            COPYENGINE_E_USER_CANCELLED,
            COPYENGINE_E_SHARING_VIOLATION_SRC,
        ] {
            let request = pending(&source, &cancel);
            assert!(post(&request, result, None).is_err());
            let error = collect(vec![request], Ok(()), Ok(true)).unwrap_err();
            assert!(error.receipts.is_empty() && error.uncertain.is_empty());
            if result == COPYENGINE_E_USER_CANCELLED {
                assert_eq!(error.error.kind(), io::ErrorKind::Interrupted);
            } else {
                assert_eq!(
                    lucis_rover_core::error::FsError::from_io(&source, &error.error).kind,
                    lucis_rover_core::error::FsErrorKind::InUse
                );
            }
            assert_eq!(osfs::read(&source).unwrap(), b"unchanged");
        }
    }

    #[test]
    fn unreported_progress_and_poison_are_explicit_without_losing_collected_receipts() {
        let _apartment = Apartment::new().unwrap();
        let temp = crate::archive::tests::Temp::new("owned-callback-poison");
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"original").unwrap();
        let cancel = CancelToken::default();
        let request = pending(&source, &cancel);
        let native = item_path(&request._item).unwrap();
        let error = collect(vec![request], Ok(()), Ok(false)).unwrap_err();
        assert!(error.uncertain.contains(&source));
        assert!(error.uncertain.contains(&native));
        assert!(error.receipts.is_empty());
        assert!(error.error.to_string().contains("without a receipt"));
        let request = pending(&source, &cancel);
        let created = recycle_owned(&request._item, &source, &temp.0.join("$RPOISON.txt"));
        post(&request, S_OK, Some(&created)).unwrap();
        let status = request.status.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = status.lock().unwrap();
                panic!("injected native progress failure");
            })
            .join()
            .is_err()
        );
        let error = collect(vec![request], Ok(()), Ok(false)).unwrap_err();
        assert!(error.uncertain.contains(&source));
        assert!(error.uncertain.contains(&native));
        assert_eq!(error.receipts.len(), 1);
        assert!(error.error.to_string().contains("poisoned"));
    }

    #[test]
    fn non_unicode_metadata_display_aliases_never_identify_another_native_name() {
        let temp = crate::archive::tests::Temp::new("owned-callback-native-name");
        let source = |unit| temp.0.join(OsString::from_wide(&[unit]));
        let first = source(0xd800);
        let other = source(0xd801);
        assert_eq!(
            lucis_rover_core::path::display_path(&first),
            lucis_rover_core::path::display_path(&other)
        );
        let data = temp.0.join("$RRAW.txt");
        osfs::write(&data, b"first raw name").unwrap();
        osfs::write(
            &paired_path(&data, u16::from(b'R'), u16::from(b'I')).unwrap(),
            info_file_bytes(&first, 1, SystemTime::now()),
        )
        .unwrap();
        assert!(ticket_for(&other, &data).is_err());
        assert_eq!(ticket_for(&first, &data).unwrap().original, first);
    }
}
