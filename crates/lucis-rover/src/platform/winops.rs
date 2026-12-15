//! Windows services for file operations: fast copy, Recycle Bin, lock holders, file clipboard.

#![forbid(unsafe_code)]

use lucis_rover_core::tasks::CancelToken;
use lucis_rover_ops::{
    osfs,
    platform::{CopyResult, Platform, RestoreReceipt, TrashError, TrashReceipt, TrashResult},
    step::{LinkKind, OwnedFile, Ticket},
};
pub(super) use lucis_rover_platform::fs::recycle::record::{info_file_bytes, read_info_file};
#[cfg(test)]
pub(super) use lucis_rover_platform::fs::volume::long_path;
pub use lucis_rover_platform::fs::volume::volume_root;
use lucis_rover_platform::fs::{FileIdentity, FileReference};
use std::{
    ffi::OsString,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(super) fn move_no_replace(source: &Path, destination: &Path) -> io::Result<()> {
    lucis_rover_platform::fs::move_no_replace(source, destination)
}

pub struct WinPlatform;

impl Platform for WinPlatform {
    fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<FileIdentity> {
        let reference = FileReference::open(src)?;
        reference.move_at_no_replace(src, dst)?;
        Ok(reference.identity())
    }

    fn volume_id(&self, path: &Path) -> Option<String> {
        lucis_rover_platform::fs::volume::volume_id(path)
    }

    fn free_space(&self, path: &Path) -> Option<u64> {
        lucis_rover_platform::fs::volume::free_space(path)
    }

    fn copy_file(
        &self,
        src: &Path,
        dst: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> io::Result<u64> {
        lucis_rover_platform::fs::copy::copied_bytes(self.copy_file_owned(src, dst, progress))
    }

    fn copy_file_owned(
        &self,
        src: &Path,
        dst: &Path,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> CopyResult {
        lucis_rover_platform::fs::copy_file(src, dst, progress)
    }

    fn can_trash(&self, path: &Path) -> bool {
        lucis_rover_platform::fs::volume::is_fixed_drive(path)
    }

    fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
        // A subst letter has no Recycle Bin: the shell deletes through it permanently, so the
        // native work addresses the target folder; receipts keep the caller's requested path.
        let native: Vec<PathBuf> = paths.iter().map(|p| subst_target(p)).collect();
        if native == paths {
            return super::recycle::trash(paths, cancel);
        }
        let requested = |p: &PathBuf| {
            native
                .iter()
                .position(|n| n == p)
                .map_or_else(|| p.clone(), |i| paths[i].clone())
        };
        let relabel = |receipts: Vec<TrashReceipt>| -> Vec<TrashReceipt> {
            receipts
                .into_iter()
                .map(|r| TrashReceipt {
                    requested: requested(&r.requested),
                    ..r
                })
                .collect()
        };
        super::recycle::trash(&native, cancel)
            .map(relabel)
            .map_err(|mut error| {
                error.receipts = relabel(std::mem::take(&mut error.receipts));
                let aliases: Vec<PathBuf> = error.uncertain.iter().map(requested).collect();
                error.uncertain.extend(aliases);
                error.uncertain.dedup();
                error.path = requested(&error.path);
                error
            })
    }

    fn trash_owned(&self, files: &[OwnedFile], cancel: &CancelToken) -> TrashResult {
        let mut receipts = Vec::new();
        for file in files {
            let native = OwnedFile {
                path: subst_target(&file.path),
                identity: file.identity,
            };
            let result = recycle_bin_for(&native.path)
                .and_then(|bin| recycle_owned_into(&native, &bin, cancel));
            match result {
                Ok(ticket) => receipts.push(TrashReceipt {
                    requested: file.path.clone(),
                    ticket,
                    complete: true,
                }),
                Err(error) => {
                    let mut error = TrashError::new(file.path.clone(), error);
                    error.receipts = receipts;
                    return Err(error);
                }
            }
        }
        Ok(receipts)
    }

    fn restore(&self, ticket: &Ticket, dst: &Path) -> io::Result<RestoreReceipt> {
        let (original, _) = read_info_file(&ticket.handle)?;
        if osfs::plain(original) != osfs::plain(ticket.original.clone()) {
            return Err(io::Error::other("the Recycle Bin entry changed"));
        }
        let data = super::recycle::data_path(&ticket.handle)?;
        let reference = FileReference::open(&data)?;
        reference.move_at_no_replace(&data, dst)?;
        let cleanup_error = match osfs::remove_file(&ticket.handle) {
            Ok(()) => None,
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => Some(error),
        };
        Ok(RestoreReceipt {
            destination: Some(reference.identity()),
            cleanup_error,
        })
    }

    fn lock_holders(&self, path: &Path) -> Result<Vec<String>, String> {
        lucis_rover_platform::fs::locks::holders(
            path,
            &lucis_rover_core::tasks::CancelToken::default(),
        )
    }

    fn create_link(&self, kind: LinkKind, target: &Path, link: &Path) -> io::Result<()> {
        match kind {
            LinkKind::Junction => lucis_rover_platform::fs::links::create_junction(target, link)
                .map(|_| ())
                .map_err(|error| error.error),
            _ => lucis_rover_ops::platform::make_link(kind, target, link),
        }
    }
}

fn subst_target(path: &Path) -> PathBuf {
    lucis_rover_platform::fs::volume::subst_resolved(path).unwrap_or_else(|| path.to_path_buf())
}

/// Moves `path` into this user's `$Recycle.Bin` folder the way the shell does: a `$R…` data item
/// plus a `$I…` record of where it came from. Used for paths the shell can't handle; Explorer
/// lists these, though it may not be able to restore them (we can).
pub(super) fn recycle_directly(path: &Path, cancel: &CancelToken) -> io::Result<Ticket> {
    recycle_into(path, &recycle_bin_for(path)?, cancel)
}

fn recycle_bin_for(path: &Path) -> io::Result<PathBuf> {
    let root = volume_root(path).ok_or_else(|| io::Error::other("no volume for this path"))?;
    let sid = lucis_rover_platform::identity::current_user_sid()?;
    let bin = root.join("$Recycle.Bin").join(sid);
    if !osfs::exists(&bin) {
        return Err(io::Error::other(
            "this drive's Recycle Bin hasn't been set up yet; delete permanently instead",
        ));
    }
    Ok(bin)
}

fn recycle_into(path: &Path, bin: &Path, cancel: &CancelToken) -> io::Result<Ticket> {
    recycle_into_with_id(path, bin, cancel, random_id)
}

fn recycle_owned_into(file: &OwnedFile, bin: &Path, cancel: &CancelToken) -> io::Result<Ticket> {
    let reference = FileReference::open(&file.path)?;
    if reference.identity() != file.identity {
        return Err(io::Error::other(
            "the copied path now identifies a different file; it was not recycled",
        ));
    }
    recycle_into_with_move(&file.path, bin, cancel, random_id, |src, dst| {
        reference.move_at_no_replace(src, dst)
    })
}

fn recycle_into_with_id(
    path: &Path,
    bin: &Path,
    cancel: &CancelToken,
    next_id: impl FnMut() -> String,
) -> io::Result<Ticket> {
    recycle_into_with_move(path, bin, cancel, next_id, move_no_replace)
}

fn recycle_into_with_move(
    path: &Path,
    bin: &Path,
    cancel: &CancelToken,
    mut next_id: impl FnMut() -> String,
    move_item: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<Ticket> {
    use std::os::windows::fs::OpenOptionsExt;
    check_recycle_cancel(cancel)?;
    let md = osfs::symlink_metadata(path)?;
    let size = if md.is_dir() {
        tree_size(path, cancel)?
    } else {
        md.len()
    };
    let (info, data, mut record) = loop {
        check_recycle_cancel(cancel)?;
        let id = next_id();
        let mut name = OsString::from(format!("$I{id}"));
        if !md.is_dir()
            && let Some(ext) = path.extension()
        {
            name.push(".");
            name.push(ext);
        }
        let info = bin.join(name);
        let data = super::recycle::data_path(&info)?;
        match osfs::symlink_metadata(&data) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .share_mode(1)
            .open(osfs::os_path(&info))
        {
            Ok(record) => break (info, data, record),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    };
    let record_reference = FileReference::from_file(&record).map_err(|error| {
        io::Error::other(format!(
            "couldn't identify the newly created Recycle Bin record {}: {error}; the unused record was retained",
            info.display()
        ))
    })?;
    let result = (|| {
        record.write_all(&info_file_bytes(path, size, SystemTime::now()))?;
        record.flush()?;
        check_recycle_cancel(cancel)?;
        move_item(path, &data)
    })();
    drop(record);
    if let Err(error) = result {
        return Err(match record_reference.discard() {
            Ok(()) => error,
            Err(cleanup) => io::Error::other(format!(
                "{error}; couldn't remove the unused Recycle Bin record: {cleanup}"
            )),
        });
    }
    Ok(Ticket {
        original: path.to_path_buf(),
        handle: info,
    })
}

fn check_recycle_cancel(cancel: &CancelToken) -> io::Result<()> {
    if cancel.is_cancelled() {
        Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"))
    } else {
        Ok(())
    }
}

fn random_id() -> String {
    use std::hash::{BuildHasher, RandomState};
    let mut n = RandomState::new().hash_one(SystemTime::now());
    (0..6)
        .map(|_| {
            let d = (n % 36) as u8;
            n /= 36;
            (if d < 10 { b'0' + d } else { b'A' + d - 10 }) as char
        })
        .collect()
}

fn tree_size(dir: &Path, cancel: &CancelToken) -> io::Result<u64> {
    let mut total = 0u64;
    for item in osfs::read_dir(dir)? {
        check_recycle_cancel(cancel)?;
        let path = item?.path();
        let meta = osfs::symlink_metadata(&path)?;
        let size = if meta.is_dir() {
            tree_size(&path, cancel)?
        } else {
            meta.len()
        };
        total = total
            .checked_add(size)
            .ok_or_else(|| io::Error::other("the folder size is too large"))?;
    }
    Ok(total)
}

pub use lucis_rover_platform::clipboard::{
    clear_clipboard, clipboard_files, clipboard_has_files, clipboard_text, set_clipboard_files,
    set_clipboard_text,
};

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_ops::{
        exec::{self, Conflict, ErrorChoice, Observer, Options, Progress, Resolution, StepError},
        platform::{TrashError, TrashReceipt},
        step::Step,
    };
    use std::{os::windows::ffi::OsStringExt, time::Duration};

    #[derive(Default)]
    struct Audit {
        errors: usize,
    }
    impl Observer for Audit {
        fn progress(&mut self, _: &Progress) {}
        fn conflict(&mut self, _: &Conflict) -> (Resolution, bool) {
            (Resolution::KeepBoth, false)
        }
        fn error(&mut self, _: &StepError) -> ErrorChoice {
            self.errors += 1;
            ErrorChoice::Skip
        }
    }

    #[test]
    fn owned_restore_reports_metadata_cleanup_without_losing_confirmed_undo() {
        use std::os::windows::fs::OpenOptionsExt;
        let temp = crate::archive::tests::Temp::new("owned-restore-cleanup");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"restorable source").unwrap();
        let ticket = recycle_into(&source, &bin, &CancelToken::default()).unwrap();
        let mut journal = lucis_rover_ops::journal::Journal::default();
        let entry = journal
            .record(
                "Owned recycle".into(),
                &exec::Report {
                    done: 1,
                    undoable: true,
                    undo: vec![Step::Restore(vec![ticket.clone()])],
                    ..exec::Report::default()
                },
            )
            .unwrap();
        let pending = journal.prepare_undo(entry).unwrap();
        let held = fs::File::options()
            .read(true)
            .share_mode(1)
            .open(lucis_rover_core::path::os_path(&ticket.handle))
            .unwrap();
        let mut audit = Audit::default();
        let report = exec::execute(
            vec![Step::Restore(vec![ticket.clone()])],
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut audit,
        );
        assert_eq!(osfs::read(&source).unwrap(), b"restorable source");
        assert!(osfs::exists(&ticket.handle));
        assert_eq!(report.done, 1);
        assert!(report.undoable);
        assert_eq!(
            report.undo,
            vec![Step::TrashOwned(vec![OwnedFile {
                path: source.clone(),
                identity: FileReference::open(&source).unwrap().identity(),
            }])]
        );
        assert_eq!(report.results, vec![source]);
        assert!(
            report.errors.is_empty(),
            "confirmed Undo must still complete"
        );
        assert_eq!(
            report.warnings.len(),
            1,
            "metadata cleanup was silently ignored"
        );
        assert_eq!(report.warnings[0].path, ticket.handle);
        assert_eq!(
            report.warnings[0].kind,
            lucis_rover_core::error::FsErrorKind::InUse
        );
        assert_eq!(audit.errors, 0, "confirmed restoration must not be retried");
        journal.finish(pending, &report);
        assert!(journal.next_undo().is_none());
        let redo = journal.next_redo().unwrap();
        assert_eq!(redo.id, entry);
        assert_eq!(redo.redo, report.undo);
        drop(held);
        osfs::remove_file(&ticket.handle).unwrap();
    }

    #[test]
    fn owned_restore_never_overwrites_a_recreated_destination() {
        let temp = crate::archive::tests::Temp::new("owned-restore-destination");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"restorable source").unwrap();
        let ticket = recycle_into(&source, &bin, &CancelToken::default()).unwrap();
        osfs::write(&source, b"new external destination").unwrap();
        let result = WinPlatform.restore(&ticket, &source);
        assert_eq!(osfs::read(&source).unwrap(), b"new external destination");
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            osfs::read(&super::super::recycle::data_path(&ticket.handle).unwrap()).unwrap(),
            b"restorable source"
        );
        assert!(osfs::exists(&ticket.handle));
    }

    #[test]
    fn same_volume_move_history_preserves_replacements_through_undo_redo_and_restart() {
        use lucis_rover_ops::journal::Journal;

        for directory in [false, true] {
            for redo in [false, true] {
                let temp = crate::archive::tests::Temp::new("same-volume-history");
                let source = temp.0.join(OsString::from_wide(&[
                    b's'.into(),
                    0xd800,
                    b'.'.into(),
                    b' '.into(),
                ]));
                let destination = temp.0.join("destination. ");
                let retained = temp.0.join("retained");
                let foreign = temp.0.join("foreign");
                let contents = |path: &Path| {
                    if directory {
                        path.join("inside.txt")
                    } else {
                        path.to_path_buf()
                    }
                };
                let create = |path: &Path, bytes: &[u8]| {
                    if directory {
                        osfs::create_dir(path).unwrap();
                    }
                    osfs::write(&contents(path), bytes).unwrap();
                };
                let run = |steps| {
                    exec::execute(
                        steps,
                        &WinPlatform,
                        Options::default(),
                        &exec::Control::default(),
                        &mut Audit::default(),
                    )
                };
                create(&source, b"original moved data");
                let original = FileReference::open(&source).unwrap();
                let moved = run(vec![Step::Move {
                    src: source.clone(),
                    dst: destination.clone(),
                    size: 19,
                }]);
                assert!(moved.errors.is_empty(), "{:?}", moved.errors);
                let mut journal = Journal::default();
                let id = journal.record("Moved owned data".into(), &moved).unwrap();
                if redo {
                    let pending = journal.prepare_undo(id).unwrap();
                    let undone = run(pending.steps().to_vec());
                    assert!(undone.errors.is_empty(), "{:?}", undone.errors);
                    journal.finish(pending, &undone);
                }
                let mut journal: Journal =
                    serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
                let prepare = |journal: &Journal| {
                    if redo {
                        journal.prepare_redo().unwrap()
                    } else {
                        journal.prepare_undo(id).unwrap()
                    }
                };
                let pending = prepare(&journal);
                let (active, absent) = if redo {
                    (&source, &destination)
                } else {
                    (&destination, &source)
                };
                osfs::rename(active, &retained).unwrap();
                create(active, b"foreign replacement");
                let failed = run(pending.steps().to_vec());
                assert!(
                    osfs::exists(active),
                    "history moved a foreign replacement: directory={directory}, redo={redo}"
                );
                assert_eq!(
                    osfs::read(&contents(active)).unwrap(),
                    b"foreign replacement"
                );
                assert_eq!(
                    osfs::read(&contents(&retained)).unwrap(),
                    b"original moved data"
                );
                assert!(!osfs::exists(absent));
                assert_eq!(failed.done, 0);
                assert_eq!(failed.errors.len(), 1);
                assert_eq!(failed.remaining, pending.steps());
                journal.finish(pending, &failed);
                let journal: Journal =
                    serde_json::from_slice(&serde_json::to_vec(&journal).unwrap()).unwrap();
                osfs::rename(active, &foreign).unwrap();
                osfs::rename(&retained, active).unwrap();
                let retried = run(prepare(&journal).steps().to_vec());
                assert!(retried.errors.is_empty(), "{:?}", retried.errors);
                assert_eq!(
                    osfs::read(&contents(absent)).unwrap(),
                    b"original moved data"
                );
                assert_eq!(
                    osfs::read(&contents(&foreign)).unwrap(),
                    b"foreign replacement"
                );
                assert_eq!(
                    FileReference::open(absent).unwrap().identity(),
                    original.identity()
                );
            }
        }
    }

    #[test]
    fn move_history_uses_the_producer_receipt_not_a_later_destination_lookup() {
        struct ReplacedAfterMove(PathBuf);
        impl Platform for ReplacedAfterMove {
            fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<FileIdentity> {
                let identity = WinPlatform.move_no_replace(src, dst)?;
                osfs::rename(dst, &self.0)?;
                osfs::write(dst, b"foreign destination")?;
                Ok(identity)
            }
        }

        let temp = crate::archive::tests::Temp::new("move-producer-receipt");
        let source = temp.0.join("source");
        let destination = temp.0.join("destination");
        let retained = temp.0.join("retained");
        osfs::write(&source, b"original data").unwrap();
        let original = FileReference::open(&source).unwrap();
        let moved = exec::execute(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 13,
            }],
            &ReplacedAfterMove(retained.clone()),
            Options::default(),
            &exec::Control::default(),
            &mut Audit::default(),
        );
        assert!(moved.errors.is_empty(), "{:?}", moved.errors);
        assert_eq!(
            moved.undo,
            vec![Step::MoveOwned {
                src: OwnedFile {
                    path: destination.clone(),
                    identity: original.identity(),
                },
                dst: source.clone(),
                size: 13,
            }]
        );
        let undone = exec::execute(
            moved.undo,
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut Audit::default(),
        );
        assert_eq!(undone.done, 0);
        assert_eq!(undone.errors.len(), 1);
        assert_eq!(osfs::read(&destination).unwrap(), b"foreign destination");
        assert_eq!(osfs::read(&retained).unwrap(), b"original data");
        assert!(!osfs::exists(&source));
    }

    #[test]
    fn owned_native_moves_reject_null_paths_without_moving_their_prefix_aliases() {
        let temp = crate::archive::tests::Temp::new("owned-native-move-null");
        let source = temp.0.join("source.txt");
        let destination = temp.0.join("destination.txt");
        osfs::write(&source, b"original source").unwrap();
        let malformed = |path: &Path| {
            let mut name = path.as_os_str().to_os_string();
            name.push(OsString::from_wide(&[0, u16::from(b'x')]));
            PathBuf::from(name)
        };
        for (src, dst) in [
            (malformed(&source), destination.clone()),
            (source.clone(), malformed(&destination)),
        ] {
            assert_eq!(
                move_no_replace(&src, &dst).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
            assert_eq!(osfs::read(&source).unwrap(), b"original source");
            assert!(!osfs::exists(&destination));
        }
    }

    #[test]
    fn owned_move_never_overwrites_a_destination_recreated_after_recycling() {
        struct RecreatedDestination {
            bin: PathBuf,
        }
        impl Platform for RecreatedDestination {
            fn move_no_replace(&self, src: &Path, dst: &Path) -> io::Result<FileIdentity> {
                WinPlatform.move_no_replace(src, dst)
            }

            fn can_trash(&self, _: &Path) -> bool {
                true
            }
            fn trash(&self, paths: &[PathBuf], cancel: &CancelToken) -> TrashResult {
                assert_eq!(paths.len(), 1);
                let path = &paths[0];
                let ticket = recycle_into(path, &self.bin, cancel)
                    .map_err(|error| TrashError::new(path.clone(), error))?;
                osfs::write(path, b"new external destination").unwrap();
                Ok(vec![TrashReceipt {
                    requested: path.clone(),
                    ticket,
                    complete: true,
                }])
            }
        }
        let temp = crate::archive::tests::Temp::new("owned-move-destination-race");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        let destination = temp.0.join("destination.txt");
        osfs::write(&source, b"incoming source").unwrap();
        osfs::write(&destination, b"old destination").unwrap();
        let mut audit = Audit::default();
        let report = exec::execute(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 15,
            }],
            &RecreatedDestination { bin },
            Options {
                policy: exec::Policy::Overwrite,
                ..Options::default()
            },
            &exec::Control::default(),
            &mut audit,
        );
        assert_eq!(
            osfs::read(&destination).unwrap(),
            b"new external destination"
        );
        assert_eq!(osfs::read(&source).unwrap(), b"incoming source");
        assert_eq!(report.done, 0);
        assert!(report.undoable);
        assert_eq!(audit.errors, 1);
        assert_eq!(report.errors.len(), 1);
        assert_eq!(
            report.errors[0].kind,
            lucis_rover_core::error::FsErrorKind::AlreadyExists
        );
        let [Step::Restore(tickets)] = report.undo.as_slice() else {
            panic!(
                "old destination lost its restore receipt: {:?}",
                report.undo
            );
        };
        assert_eq!(
            osfs::read(&super::super::recycle::data_path(&tickets[0].handle).unwrap()).unwrap(),
            b"old destination"
        );
    }

    #[test]
    fn owned_native_no_replace_moves_preserve_case_only_renames() {
        let temp = crate::archive::tests::Temp::new("owned-move-case-only");
        let source = temp.0.join("Case.txt");
        let destination = temp.0.join("case.txt");
        osfs::write(&source, b"case-only source").unwrap();
        let report = exec::execute(
            vec![Step::Move {
                src: source.clone(),
                dst: destination.clone(),
                size: 16,
            }],
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut Audit::default(),
        );
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(osfs::read(&destination).unwrap(), b"case-only source");
        assert_eq!(
            osfs::read_dir(&temp.0)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name(),
            "case.txt"
        );
        let undo = exec::execute(
            report.undo,
            &WinPlatform,
            Options::default(),
            &exec::Control::default(),
            &mut Audit::default(),
        );
        assert!(undo.errors.is_empty(), "{:?}", undo.errors);
        assert_eq!(osfs::read(&source).unwrap(), b"case-only source");
        assert_eq!(
            osfs::read_dir(&temp.0)
                .unwrap()
                .next()
                .unwrap()
                .unwrap()
                .file_name(),
            "Case.txt"
        );
    }

    #[test]
    fn owned_native_moves_keep_both_when_file_and_folder_names_clash() {
        for source_is_dir in [false, true] {
            let temp = crate::archive::tests::Temp::new("owned-move-type-clash");
            let source = temp.0.join("source");
            let destination = temp.0.join("destination");
            if source_is_dir {
                osfs::create_dir(&source).unwrap();
                osfs::write(&source.join("data.txt"), b"source contents").unwrap();
                osfs::write(&destination, b"existing destination").unwrap();
            } else {
                osfs::write(&source, b"source contents").unwrap();
                osfs::create_dir(&destination).unwrap();
                osfs::write(&destination.join("data.txt"), b"existing destination").unwrap();
            }
            let report = exec::execute(
                vec![Step::Move {
                    src: source.clone(),
                    dst: destination.clone(),
                    size: 0,
                }],
                &WinPlatform,
                Options::default(),
                &exec::Control::default(),
                &mut Audit::default(),
            );
            assert!(report.errors.is_empty(), "{:?}", report.errors);
            assert_eq!(report.done, 1);
            assert!(!osfs::exists(&source));
            let [created] = report.results.as_slice() else {
                panic!("missing completed move destination: {:?}", report.results);
            };
            let (created, existing) = if source_is_dir {
                (created.join("data.txt"), destination)
            } else {
                (created.clone(), destination.join("data.txt"))
            };
            assert_eq!(osfs::read(&created).unwrap(), b"source contents");
            assert_eq!(osfs::read(&existing).unwrap(), b"existing destination");
        }
    }

    #[test]
    fn owned_bin_round_trip_preserves_non_unicode_suffixes_and_display_aliases() {
        let temp = crate::archive::tests::Temp::new("owned-native-bin");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let name = |unit| OsString::from_wide(&[u16::from(b'f'), u16::from(b'.'), unit]);
        let original = temp.0.join(name(0xd800));
        let alias = temp.0.join(name(0xfffd));
        osfs::write(&original, b"raw source").unwrap();
        osfs::write(&alias, b"different display alias").unwrap();
        let ticket = recycle_into(&original, &bin, &CancelToken::default()).unwrap();
        assert!(!osfs::exists(&original));
        assert_eq!(ticket.handle.extension(), original.extension());
        assert_eq!(read_info_file(&ticket.handle).unwrap().0, original);
        WinPlatform.restore(&ticket, &original).unwrap();
        assert_eq!(osfs::read(&original).unwrap(), b"raw source");
        assert_eq!(osfs::read(&alias).unwrap(), b"different display alias");
        assert!(!osfs::exists(&ticket.handle));
        lucis_rover_ops::platform::remove_all(&temp.0).unwrap();
    }

    #[test]
    fn direct_recycling_never_overwrites_colliding_owned_bin_records_or_data() {
        let temp = crate::archive::tests::Temp::new("owned-bin-collision");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"source").unwrap();
        let old_info = bin.join("$IFIRST.txt");
        let old_data = bin.join("$RSECOND.txt");
        osfs::write(&old_info, b"older record").unwrap();
        osfs::write(&old_data, b"older data").unwrap();
        let mut ids = ["FIRST", "SECOND", "THIRD"].into_iter();
        let ticket = recycle_into_with_id(&source, &bin, &CancelToken::default(), || {
            ids.next()
                .expect("collision retries should be bounded")
                .to_owned()
        })
        .unwrap();
        assert_eq!(ticket.handle, bin.join("$ITHIRD.txt"));
        assert_eq!(osfs::read(&old_info).unwrap(), b"older record");
        assert_eq!(osfs::read(&old_data).unwrap(), b"older data");
        assert_eq!(
            osfs::read(&super::super::recycle::data_path(&ticket.handle).unwrap()).unwrap(),
            b"source"
        );
    }

    #[test]
    fn guarded_owned_bin_recycling_preserves_native_names_and_rejects_foreign_sources() {
        let temp = crate::archive::tests::Temp::new("guarded-owned-bin");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("copied.txt.");
        let alias = temp.0.join("copied.txt");
        osfs::write(&source, b"owned copy").unwrap();
        osfs::write(&alias, b"plain alias").unwrap();
        let owned = OwnedFile {
            path: source.clone(),
            identity: FileReference::open(&source).unwrap().identity(),
        };
        let ticket = recycle_owned_into(&owned, &bin, &CancelToken::default()).unwrap();
        assert_eq!(read_info_file(&ticket.handle).unwrap().0, source);
        WinPlatform.restore(&ticket, &source).unwrap();
        assert_eq!(osfs::read(&source).unwrap(), b"owned copy");
        assert_eq!(osfs::read(&alias).unwrap(), b"plain alias");
        let retained = temp.0.join("retained");
        osfs::rename(&source, &retained).unwrap();
        osfs::write(&source, b"foreign replacement").unwrap();
        assert!(recycle_owned_into(&owned, &bin, &CancelToken::default()).is_err());
        assert_eq!(osfs::read(&source).unwrap(), b"foreign replacement");
        assert_eq!(osfs::read(&retained).unwrap(), b"owned copy");
        assert_eq!(osfs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn direct_recycling_keeps_a_data_collision_created_after_record_reservation() {
        let temp = crate::archive::tests::Temp::new("owned-bin-reservation-race");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        let source = temp.0.join("source.txt");
        osfs::write(&source, b"source data").unwrap();
        let error = recycle_into_with_move(
            &source,
            &bin,
            &CancelToken::default(),
            || "RACE".to_owned(),
            |src, dst| {
                osfs::write(dst, b"competing bin data").unwrap();
                move_no_replace(src, dst)
            },
        )
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(osfs::read(&source).unwrap(), b"source data");
        assert_eq!(
            osfs::read(&bin.join("$RRACE.txt")).unwrap(),
            b"competing bin data"
        );
        assert!(!osfs::exists(&bin.join("$IRACE.txt")));
    }

    #[test]
    fn cancellation_before_direct_recycling_creates_no_record_and_keeps_the_source() {
        let temp = crate::archive::tests::Temp::new("owned-bin-cancel");
        let source = temp.0.join("source.txt");
        let bin = temp.0.join("bin");
        osfs::create_dir(&bin).unwrap();
        osfs::write(&source, b"source").unwrap();
        let cancel = CancelToken::default();
        cancel.cancel();
        assert_eq!(
            recycle_into(&source, &bin, &cancel).unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        assert_eq!(osfs::read(&source).unwrap(), b"source");
        assert_eq!(osfs::read_dir(&bin).unwrap().count(), 0);
    }

    #[test]
    fn receipt_reader_rejects_oversized_or_unterminated_owned_metadata() {
        let temp = crate::archive::tests::Temp::new("owned-bin-malformed");
        let info = temp.0.join("$Ibad.txt");
        osfs::write(&info, vec![0; (128 << 10) + 2]).unwrap();
        assert!(
            read_info_file(&info)
                .unwrap_err()
                .to_string()
                .contains("too large")
        );
        let mut bytes = info_file_bytes(
            Path::new(r"C:\source\original.txt"),
            1,
            SystemTime::UNIX_EPOCH,
        );
        let length = bytes.len();
        bytes[length - 2..].copy_from_slice(&u16::from(b'x').to_le_bytes());
        osfs::write(&info, bytes).unwrap();
        assert!(
            read_info_file(&info)
                .unwrap_err()
                .to_string()
                .contains("invalid")
        );
    }

    #[test]
    fn expands_non_unicode_special_paths_without_changing_the_filename() {
        let temp = crate::archive::tests::Temp::new("native-long-path");
        let name = OsString::from_wide(&[0xd800, b'x' as u16, b'.' as u16]);
        let original = temp.0.join(&name);
        osfs::write(&original, b"exact native file").unwrap();
        let expanded = long_path(&original);
        assert_eq!(expanded.file_name(), Some(name.as_os_str()));
        assert_eq!(osfs::read(&expanded).unwrap(), b"exact native file");
        lucis_rover_ops::platform::remove_all(&temp.0).unwrap();
    }

    #[test]
    fn parses_info_files() {
        let dir = std::env::temp_dir().join(format!("mp-info-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let original: Vec<u16> = r"C:\Users\x\report.txt".encode_utf16().chain([0]).collect();
        let mut data = Vec::new();
        data.extend(2i64.to_le_bytes());
        data.extend(1234i64.to_le_bytes());
        data.extend(99i64.to_le_bytes());
        data.extend((original.len() as u32).to_le_bytes());
        data.extend(original.iter().flat_map(|c| c.to_le_bytes()));
        let file = dir.join("$IABC123.txt");
        fs::write(&file, data).unwrap();
        let (path, time) = read_info_file(&file).unwrap();
        assert_eq!(path, PathBuf::from(r"C:\Users\x\report.txt"));
        assert_eq!(time, 99);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn same_volume_ids_for_one_drive() {
        let p = WinPlatform;
        let temp = std::env::temp_dir();
        assert!(p.volume_id(&temp).is_some());
        assert_eq!(
            p.volume_id(&temp),
            p.volume_id(&temp.join("does-not-exist"))
        );
        assert!(p.free_space(&temp).unwrap() > 0);
    }

    #[test]
    fn copies_with_progress_and_refuses_to_overwrite() {
        let dir = std::env::temp_dir().join(format!("mp-copy-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (src, dst) = (dir.join("a.bin"), dir.join("b.bin"));
        fs::write(&src, vec![7u8; 300_000]).unwrap();
        let mut last = 0;
        let n = WinPlatform
            .copy_file(&src, &dst, &mut |done| {
                last = done;
                true
            })
            .unwrap();
        assert_eq!((n, last), (300_000, 300_000));
        assert_eq!(fs::read(&dst).unwrap().len(), 300_000);
        assert!(WinPlatform.copy_file(&src, &dst, &mut |_| true).is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn owned_native_copy_uses_the_selected_special_source_for_size_and_bytes() {
        let temp = crate::archive::tests::Temp::new("owned-copy-special-source");
        let alias = temp.0.join("source");
        osfs::write(&alias, b"alias").unwrap();
        for (index, name) in ["source.", "source "].into_iter().enumerate() {
            let source = temp.0.join(name);
            let destination = temp.0.join(format!("copied-{index}.txt"));
            osfs::write(&source, b"selected native source").unwrap();
            let copied = WinPlatform
                .copy_file(&source, &destination, &mut |_| true)
                .unwrap();
            assert_eq!(osfs::read(&destination).unwrap(), b"selected native source");
            assert_eq!(copied, b"selected native source".len() as u64);
        }
        assert_eq!(osfs::read(&alias).unwrap(), b"alias");
    }

    #[test]
    fn owned_native_copy_rejects_null_destinations_without_creating_the_prefix_alias() {
        let temp = crate::archive::tests::Temp::new("owned-copy-null");
        let source = temp.0.join("source.txt");
        let alias = temp.0.join("copied.txt");
        let mut name = alias.as_os_str().to_os_string();
        name.push(OsString::from_wide(&[0, u16::from(b'x')]));
        osfs::write(&source, b"original source").unwrap();
        let result = WinPlatform.copy_file(&source, &PathBuf::from(name), &mut |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(osfs::read(&source).unwrap(), b"original source");
        assert!(!osfs::exists(&alias));
        let mut name = source.as_os_str().to_os_string();
        name.push(OsString::from_wide(&[0, u16::from(b'x')]));
        let result = WinPlatform.copy_file(&PathBuf::from(name), &alias, &mut |_| true);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
        assert_eq!(osfs::read(&source).unwrap(), b"original source");
        assert!(!osfs::exists(&alias));
    }

    #[test]
    fn owned_native_copy_contains_progress_panics_and_cleans_partial_output() {
        const CASE: &str = "platform::winops::tests::owned_native_copy_contains_progress_panics_and_cleans_partial_output";
        const FIXTURE: &str = "LUCIS_ROVER_TEST_COPY_PANIC_FIXTURE";
        if let Some(root) = std::env::var_os(FIXTURE) {
            let root = PathBuf::from(root);
            let source = root.join("source.bin");
            let destination = root.join("copy.bin");
            let error = WinPlatform
                .copy_file(&source, &destination, &mut |done| {
                    if done > 0 {
                        panic!("owned copy progress panic");
                    }
                    true
                })
                .unwrap_err();
            assert!(error.to_string().contains("owned copy progress panic"));
            assert!(!osfs::exists(&destination));
            assert_eq!(osfs::read(&source).unwrap(), vec![7; 300_000]);
            return;
        }
        let temp = crate::archive::tests::Temp::new("owned-copy-panic-child");
        osfs::write(&temp.0.join("source.bin"), vec![7; 300_000]).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args(["--exact", CASE, "--nocapture"])
            .env(FIXTURE, &temp.0)
            .env("RUST_BACKTRACE", "0");
        let result =
            crate::platform::process::capture(&mut child, Duration::from_secs(60), None, 256 << 10)
                .unwrap();
        assert!(
            result.status.success(),
            "owned native panic probe exited {}:\n{}\n{}",
            result.status,
            result.stdout,
            result.stderr
        );
    }

    #[test]
    fn owned_native_copy_cancellation_removes_its_partial_output() {
        let temp = crate::archive::tests::Temp::new("owned-copy-cancel");
        let source = temp.0.join("source.bin");
        let destination = temp.0.join("copy.bin");
        osfs::write(&source, vec![7; 300_000]).unwrap();
        let error = WinPlatform
            .copy_file(&source, &destination, &mut |done| done == 0)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert_eq!(osfs::read(&source).unwrap(), vec![7; 300_000]);
        assert!(!osfs::exists(&destination));
    }

    /// Touches the real Recycle Bin; requires explicit permission as well as `--ignored`.
    #[test]
    #[ignore = "uses the real Recycle Bin; requires LUCIS_ROVER_ALLOW_RECYCLE_TESTS=1"]
    fn trash_and_restore_round_trip() {
        crate::platform::require_live_test("LUCIS_ROVER_ALLOW_RECYCLE_TESTS");
        let p = WinPlatform;
        let temp = crate::archive::tests::Temp::new("trash");
        let dir = &temp.0;
        let file = dir.join("recycle me.txt");
        fs::write(&file, "hello").unwrap();
        assert!(p.can_trash(&file));
        let tickets = p
            .trash(std::slice::from_ref(&file), &CancelToken::default())
            .unwrap();
        assert!(!file.exists());
        assert_eq!(tickets.len(), 1);
        p.restore(&tickets[0].ticket, &file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "terminates an owned lock holder; requires LUCIS_ROVER_ALLOW_LOCK_TESTS=1"]
    fn ends_programs_that_lock_a_file() {
        crate::platform::require_live_test("LUCIS_ROVER_ALLOW_LOCK_TESTS");
        use std::os::windows::process::CommandExt;
        let temp = crate::archive::tests::Temp::new("locked");
        let file = temp.0.join("locked.txt");
        fs::write(&file, "x").unwrap();
        let script = format!(
            "$f = [IO.File]::Open('{}', 'Open', 'ReadWrite', 'None'); Start-Sleep 30",
            file.display().to_string().replace('\'', "''")
        );
        // Its own (hidden) console: ending a console program closes the console it is attached to.
        let mut child = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", &script])
            .creation_flags(crate::platform::process::CREATE_NO_WINDOW)
            .spawn()
            .unwrap();
        let start = std::time::Instant::now();
        while WinPlatform.lock_holders(&file).unwrap().is_empty() {
            assert!(start.elapsed() < Duration::from_secs(15), "never locked");
            std::thread::sleep(Duration::from_millis(100));
        }
        let review =
            lucis_rover_platform::fs::locks::review(&file, &CancelToken::default()).unwrap();
        let report = review.close(true).unwrap();
        assert!(report.error.is_none(), "{:?}", report.error);
        assert!(child.wait().is_ok());
        assert!(WinPlatform.lock_holders(&file).unwrap().is_empty());
        fs::remove_file(&file).unwrap();
    }

    #[test]
    fn junction_target_preserves_native_utf16_instead_of_its_display_alias() {
        for (name, alias_name) in [
            (OsString::from_wide(&[0xd800]), OsString::from("\u{fffd}")),
            (OsString::from("native. "), OsString::from("native")),
        ] {
            let temp = crate::archive::tests::Temp::new("junction-native-target");
            let native = temp.0.join(name);
            let alias = temp.0.join(alias_name);
            for (path, bytes) in [
                (&native, b"native".as_slice()),
                (&alias, b"alias".as_slice()),
            ] {
                osfs::create_dir(path).unwrap();
                osfs::write(&path.join("inside.txt"), bytes).unwrap();
            }
            let link = temp
                .0
                .join(OsString::from_wide(&[0xd801, b'.'.into(), b' '.into()]));
            let run = |steps| {
                exec::execute(
                    steps,
                    &WinPlatform,
                    Options::default(),
                    &exec::Control::default(),
                    &mut Audit::default(),
                )
            };
            let made = run(vec![Step::MakeLink {
                target: native.clone(),
                link: link.clone(),
                kind: LinkKind::Junction,
            }]);
            assert!(made.errors.is_empty(), "{:?}", made.errors);
            assert_eq!(osfs::read(&link.join("inside.txt")).unwrap(), b"native");
            let undone =
                run(serde_json::from_slice(&serde_json::to_vec(&made.undo).unwrap()).unwrap());
            assert!(undone.errors.is_empty(), "{:?}", undone.errors);
            assert!(!osfs::exists(&link));
            let restored =
                run(serde_json::from_slice(&serde_json::to_vec(&undone.undo).unwrap()).unwrap());
            assert!(restored.errors.is_empty(), "{:?}", restored.errors);
            assert_eq!(osfs::read(&link.join("inside.txt")).unwrap(), b"native");
            assert_eq!(osfs::read(&alias.join("inside.txt")).unwrap(), b"alias");
        }
    }

    #[test]
    fn junction_copy_and_cross_volume_move_preserve_the_link_not_its_contents() {
        use lucis_rover_ops::plan::{Kind, plan};

        struct CrossVolume;
        impl Platform for CrossVolume {
            fn volume_id(&self, _: &Path) -> Option<String> {
                None
            }

            fn move_no_replace(&self, _: &Path, _: &Path) -> io::Result<FileIdentity> {
                Err(io::Error::from_raw_os_error(17))
            }

            fn move_owned_no_replace(&self, _: &OwnedFile, _: &Path) -> io::Result<()> {
                Err(io::Error::from_raw_os_error(17))
            }

            fn create_link(&self, kind: LinkKind, target: &Path, link: &Path) -> io::Result<()> {
                WinPlatform.create_link(kind, target, link)
            }

            fn link_kind(&self, path: &Path) -> Option<LinkKind> {
                WinPlatform.link_kind(path)
            }
        }

        for kind in [Kind::Copy, Kind::Move] {
            let temp = crate::archive::tests::Temp::new("junction-transfer");
            let target = temp.0.join("target");
            let source = temp.0.join("source");
            let destination = temp.0.join("destination");
            osfs::create_dir(&target).unwrap();
            osfs::create_dir(&destination).unwrap();
            osfs::write(&target.join("inside.txt"), b"target bytes").unwrap();
            WinPlatform
                .create_link(LinkKind::Junction, &target, &source)
                .unwrap();
            let control = exec::Control::default();
            let planned = plan(
                kind,
                std::slice::from_ref(&source),
                &destination,
                &CrossVolume,
                &control,
            );
            assert!(planned.problems.is_empty());
            let report = exec::execute(
                planned.steps,
                &CrossVolume,
                Options::default(),
                &control,
                &mut Audit::default(),
            );
            assert!(report.errors.is_empty(), "{kind:?}: {:?}", report.errors);
            let copied = destination.join("source");
            assert_eq!(WinPlatform.link_kind(&copied), Some(LinkKind::Junction));
            assert_eq!(
                osfs::read(&copied.join("inside.txt")).unwrap(),
                b"target bytes"
            );
            assert_eq!(osfs::exists(&source), kind == Kind::Copy);
            assert_eq!(
                osfs::read(&target.join("inside.txt")).unwrap(),
                b"target bytes"
            );
            assert!(report.undoable);
            assert!(!report.undo.is_empty());
        }
    }

    #[test]
    fn junctions_are_made_undone_and_redone() {
        use lucis_rover_ops::{
            exec::{
                Control, ErrorChoice, Observer, Options, Progress, Resolution, StepError, execute,
            },
            step::Step,
        };
        struct Quiet;
        impl Observer for Quiet {
            fn progress(&mut self, _: &Progress) {}
            fn conflict(&mut self, _: &lucis_rover_ops::exec::Conflict) -> (Resolution, bool) {
                (Resolution::Skip, false)
            }
            fn error(&mut self, e: &StepError) -> ErrorChoice {
                panic!("{}", e.message());
            }
        }
        let run = |steps| {
            execute(
                steps,
                &WinPlatform,
                Options::default(),
                &Control::default(),
                &mut Quiet,
            )
        };
        let dir = std::env::temp_dir().join(format!("mp-junction-{}", std::process::id()));
        let target = dir.join("real folder");
        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("inside.txt"), "inside").unwrap();
        let link = dir.join("jump");
        let make = vec![Step::MakeLink {
            target: target.clone(),
            link: link.clone(),
            kind: LinkKind::Junction,
        }];
        let made = run(make.clone());
        assert_eq!(
            fs::read_to_string(link.join("inside.txt")).unwrap(),
            "inside"
        );
        assert_eq!(WinPlatform.link_kind(&link), Some(LinkKind::Junction));
        assert_eq!(WinPlatform.link_kind(&target), None);
        let undone = run(made.undo);
        assert!(fs::symlink_metadata(&link).is_err());
        assert!(target.join("inside.txt").exists());
        assert!(matches!(
            undone.undo.as_slice(),
            [Step::RestoreLink { link: restored, snapshot }]
                if restored == &link && snapshot.kind() == LinkKind::Junction
        ));
        let persisted = serde_json::to_vec(&undone.undo).unwrap();
        run(serde_json::from_slice(&persisted).unwrap());
        assert_eq!(
            fs::read_to_string(link.join("inside.txt")).unwrap(),
            "inside"
        );
        fs::remove_dir(&link).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn info_files_round_trip() {
        let original = Path::new(r"C:\some\deep\folder\name.txt");
        let bytes = info_file_bytes(original, 42, SystemTime::UNIX_EPOCH);
        let path = std::env::temp_dir().join(format!("mp-info-rt-{}", std::process::id()));
        fs::write(&path, bytes).unwrap();
        let (p, when) = read_info_file(&path).unwrap();
        assert_eq!(p, original);
        assert_eq!(when, 116_444_736_000_000_000);
        let _ = fs::remove_file(path);
    }

    #[test]
    #[ignore = "uses the real Recycle Bin; requires LUCIS_ROVER_ALLOW_RECYCLE_TESTS=1"]
    fn recycles_and_restores_long_and_special_paths() {
        crate::platform::require_live_test("LUCIS_ROVER_ALLOW_RECYCLE_TESTS");
        let p = WinPlatform;
        let temp = crate::archive::tests::Temp::new("trash-long");
        let dir = &temp.0;
        let deep = dir.join("d".repeat(120)).join("e".repeat(120));
        osfs::create_dir_all(&deep).unwrap();
        let long = deep.join("long file.txt");
        let special = dir.join("CON");
        osfs::write(&long, "long").unwrap();
        osfs::write(&special, "special").unwrap();
        let tickets = p
            .trash(&[long.clone(), special.clone()], &CancelToken::default())
            .unwrap();
        assert_eq!(tickets.len(), 2);
        assert!(!osfs::exists(&long) && !osfs::exists(&special));
        for t in &tickets {
            p.restore(&t.ticket, &t.ticket.original).unwrap();
        }
        assert_eq!(osfs::read(&long).unwrap(), b"long");
        assert_eq!(osfs::read(&special).unwrap(), b"special");
        fs::remove_dir_all(lucis_rover_core::path::os_path(dir)).unwrap();
    }

    /// Removes a temporary `subst` drive letter even when an assertion fails.
    struct SubstDrive(String);

    impl Drop for SubstDrive {
        fn drop(&mut self) {
            let _ = std::process::Command::new("subst")
                .args([self.0.as_str(), "/D"])
                .status();
        }
    }

    #[test]
    #[ignore = "uses the real Recycle Bin and a temporary subst letter; requires LUCIS_ROVER_ALLOW_RECYCLE_TESTS=1"]
    fn recycles_and_restores_through_a_subst_drive() {
        crate::platform::require_live_test("LUCIS_ROVER_ALLOW_RECYCLE_TESTS");
        let p = WinPlatform;
        let temp = crate::archive::tests::Temp::new("trash-subst");
        let letter = ('M'..='Z')
            .rev()
            .map(|l| format!("{l}:"))
            .find(|d| !Path::new(&format!("{d}\\")).exists())
            .expect("no free drive letter for the subst test");
        let status = std::process::Command::new("subst")
            .arg(&letter)
            .arg(&temp.0)
            .status()
            .unwrap();
        assert!(status.success(), "subst {letter} failed");
        let drive = SubstDrive(letter);
        let aliased = PathBuf::from(format!("{}\\recycle via subst.txt", drive.0));
        let real = temp.0.join("recycle via subst.txt");
        fs::write(&aliased, "subst").unwrap();
        assert!(p.can_trash(&aliased));
        let tickets = p
            .trash(std::slice::from_ref(&aliased), &CancelToken::default())
            .unwrap();
        assert_eq!(tickets.len(), 1);
        assert!(!aliased.exists() && !real.exists());
        p.restore(&tickets[0].ticket, &tickets[0].ticket.original)
            .unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "subst");
        assert_eq!(fs::read_to_string(&aliased).unwrap(), "subst");
        assert_eq!(tickets[0].requested, aliased);
        let owned_alias = PathBuf::from(format!("{}\\owned via subst.txt", drive.0));
        let owned_real = temp.0.join("owned via subst.txt");
        fs::write(&owned_alias, "owned").unwrap();
        let file = OwnedFile {
            path: owned_alias.clone(),
            identity: FileReference::open(&owned_alias).unwrap().identity(),
        };
        let owned = p
            .trash_owned(std::slice::from_ref(&file), &CancelToken::default())
            .unwrap();
        assert!(!owned_real.exists());
        p.restore(&owned[0].ticket, &owned[0].ticket.original)
            .unwrap();
        assert_eq!(fs::read_to_string(&owned_real).unwrap(), "owned");
        drop(drive);
        fs::remove_dir_all(&temp.0).unwrap();
    }
}
