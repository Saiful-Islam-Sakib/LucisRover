use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

use lucis_rover_core::{path, tasks::CancelToken};
use windows::{
    Win32::{
        Foundation::{ERROR_MORE_DATA, WIN32_ERROR},
        System::RestartManager::{
            CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RM_UNIQUE_PROCESS, RmCritical, RmEndSession,
            RmExplorer, RmForceShutdown, RmGetList, RmRegisterResources, RmService, RmShutdown,
            RmStartSession,
        },
    },
    core::{PCWSTR, PWSTR},
};

use crate::{process::OwnedProcess, wstr};

use super::{FileIdentity, FileReference};

const MAX_HOLDERS: usize = 4096;

#[derive(Debug)]
pub enum LookupError {
    Cancelled,
    Failed(String),
}

impl std::fmt::Display for LookupError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("Program review was cancelled."),
            Self::Failed(error) => formatter.write_str(error),
        }
    }
}

impl std::error::Error for LookupError {}

impl From<String> for LookupError {
    fn from(error: String) -> Self {
        Self::Failed(error)
    }
}

impl From<&str> for LookupError {
    fn from(error: &str) -> Self {
        Self::Failed(error.into())
    }
}

struct Session {
    id: u32,
    ended: bool,
}

impl Session {
    fn new() -> Result<Self, String> {
        let mut session = 0;
        let mut key = [0; CCH_RM_SESSION_KEY as usize + 1];
        // SAFETY: both native outputs have their required sizes and remain writable.
        checked(unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) })?;
        Ok(Self {
            id: session,
            ended: false,
        })
    }

    fn id(&self) -> u32 {
        self.id
    }

    fn finish(mut self) -> Result<(), String> {
        self.ended = true;
        // SAFETY: this is our original session; it is ended at most once.
        checked(unsafe { RmEndSession(self.id) })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.ended {
            self.ended = true;
            // SAFETY: only the original still-owned session is ended.
            if let Err(error) = checked(unsafe { RmEndSession(self.id) }) {
                eprintln!("Restart Manager session cleanup failed: {error}");
            }
        }
    }
}

fn checked(status: WIN32_ERROR) -> Result<(), String> {
    if status.0 == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(status.0 as i32).to_string())
    }
}

fn finished<T, E>(result: Result<T, E>, cleanup: Result<(), String>) -> Result<T, E>
where
    E: From<String> + std::fmt::Display,
{
    match (result, cleanup) {
        (Ok(result), Ok(())) => Ok(result),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(format!("Restart Manager cleanup failed: {error}").into()),
        (Err(error), Err(cleanup)) => {
            Err(format!("{error}; Restart Manager cleanup: {cleanup}").into())
        }
    }
}

fn resource_path(target: &Path) -> Result<Vec<u16>, String> {
    let wide = wstr::wide_path_checked(target).map_err(|error| error.to_string())?;
    let plain = path::plain_path(target.to_path_buf());
    if !plain.is_absolute()
        || plain.components().any(|component| match component {
            Component::Normal(name) => name
                .to_str()
                .is_none_or(|name| path::is_special_name(name) || name.contains(':')),
            Component::Prefix(prefix) => !matches!(
                prefix.kind(),
                std::path::Prefix::Disk(_) | std::path::Prefix::UNC(_, _)
            ),
            Component::ParentDir => true,
            _ => false,
        })
    {
        return Err(
            "Windows program-close does not support this literal name or native namespace. Close the program directly; no display alias was inspected."
                .into(),
        );
    }
    Ok(wide)
}

fn unique(process: &RM_UNIQUE_PROCESS) -> (u32, u64) {
    (
        process.dwProcessId,
        u64::from(process.ProcessStartTime.dwHighDateTime) << 32
            | u64::from(process.ProcessStartTime.dwLowDateTime),
    )
}

fn label(info: &RM_PROCESS_INFO) -> String {
    format!(
        "{} (PID {})",
        wstr::from_wide(&info.strAppName),
        info.Process.dwProcessId
    )
}

fn list(session: &Session, cancel: &CancelToken) -> Result<Vec<RM_PROCESS_INFO>, LookupError> {
    let mut infos = vec![RM_PROCESS_INFO::default(); 8];
    for _ in 0..8 {
        if cancel.is_cancelled() {
            return Err(LookupError::Cancelled);
        }
        let (mut needed, mut count, mut reasons) = (0, infos.len() as u32, 0);
        // SAFETY: the initialized array and all scalar outputs have live writable storage.
        let status = unsafe {
            RmGetList(
                session.id(),
                &mut needed,
                &mut count,
                Some(infos.as_mut_ptr()),
                &mut reasons,
            )
        };
        if status == ERROR_MORE_DATA {
            let needed = needed as usize;
            if needed > MAX_HOLDERS {
                return Err(
                    "Windows returned more than 4,096 lock holders; none were closed.".into(),
                );
            }
            infos.resize(
                needed.saturating_add(4).min(MAX_HOLDERS),
                RM_PROCESS_INFO::default(),
            );
            continue;
        }
        checked(status)?;
        if count as usize > infos.len() {
            return Err("Windows returned an invalid program-list length.".into());
        }
        infos.truncate(count as usize);
        return Ok(infos);
    }
    Err("The lock-holder list kept changing; review it again before closing programs.".into())
}

fn inspect(target: &Path, cancel: &CancelToken) -> Result<Vec<RM_PROCESS_INFO>, LookupError> {
    if cancel.is_cancelled() {
        return Err(LookupError::Cancelled);
    }
    let wide = resource_path(target)?;
    let session = Session::new()?;
    let files = [PCWSTR(wide.as_ptr())];
    // SAFETY: the single checked terminated path is retained until registration returns.
    let result = checked(unsafe { RmRegisterResources(session.id(), Some(&files), None, None) })
        .map_err(LookupError::Failed)
        .and_then(|()| list(&session, cancel));
    finished(result, session.finish())
}

pub fn holders(target: &Path, cancel: &CancelToken) -> Result<Vec<String>, String> {
    let file = FileReference::open(target).map_err(|error| error.to_string())?;
    if file.metadata().map_err(|error| error.to_string())?.is_dir() {
        return Ok(Vec::new());
    }
    let identity = file.identity();
    drop(file);
    let infos = inspect_pinned(target, identity, cancel).map_err(|error| error.to_string())?;
    Ok(infos.iter().map(label).collect())
}

/// Restart Manager lists every process with an open handle to a file another process holds,
/// including our own metadata-only reference. So the entry is pinned by identity and inspected
/// with no handle of ours open; the identity is re-checked before and after the lookup.
fn inspect_pinned(
    target: &Path,
    identity: FileIdentity,
    cancel: &CancelToken,
) -> Result<Vec<RM_PROCESS_INFO>, LookupError> {
    let unchanged = || -> Result<(), LookupError> {
        if same_entry(target, identity)? {
            Ok(())
        } else {
            Err("The file changed during program lookup; no replacement was inspected.".into())
        }
    };
    unchanged()?;
    let infos = inspect(target, cancel)?;
    unchanged()?;
    Ok(infos)
}

/// Compares the entry now at `target` with a pinned identity; the brief handle is closed on return.
fn same_entry(target: &Path, identity: FileIdentity) -> Result<bool, String> {
    Ok(FileReference::open(target)
        .map_err(|error| error.to_string())?
        .identity()
        == identity)
}

fn admissible(info: &RM_PROCESS_INFO) -> Result<(), String> {
    let reason = if info.Process.dwProcessId == std::process::id() {
        Some("this app; close its preview or viewer of this file, then retry")
    } else if info.ApplicationType == RmCritical {
        Some("part of Windows and cannot be closed")
    } else if info.ApplicationType == RmExplorer {
        Some("Explorer; close that window or its preview pane")
    } else if info.ApplicationType == RmService {
        Some("a Windows service; use Services instead of closing its possibly shared host")
    } else {
        None
    };
    match reason {
        Some(reason) => Err(format!(
            "{} is {reason}. No programs were closed.",
            label(info)
        )),
        None => Ok(()),
    }
}

pub struct Review {
    target: PathBuf,
    identity: FileIdentity,
    programs: Vec<(RM_PROCESS_INFO, OwnedProcess)>,
}

pub struct CloseReport {
    pub stopped: usize,
    pub error: Option<String>,
}

pub fn review(target: &Path, cancel: &CancelToken) -> Result<Review, LookupError> {
    if cancel.is_cancelled() {
        return Err(LookupError::Cancelled);
    }
    resource_path(target)?;
    let file = FileReference::open(target).map_err(|error| error.to_string())?;
    if !file
        .metadata()
        .map_err(|error| error.to_string())?
        .is_file()
    {
        return Err("Windows program-close only supports ordinary files.".into());
    }
    let pinned = file.identity();
    drop(file);
    let mut programs = Vec::new();
    let mut seen = HashSet::new();
    for info in inspect_pinned(target, pinned, cancel)? {
        if cancel.is_cancelled() {
            return Err(LookupError::Cancelled);
        }
        admissible(&info)?;
        let identity = unique(&info.Process);
        if seen.insert(identity) {
            let process = OwnedProcess::observe_verified(identity.0, identity.1)
                .map_err(|error| error.to_string())?;
            programs.push((info, process));
        }
    }
    if !same_entry(target, pinned)? {
        return Err("The file changed during review; no programs were closed.".into());
    }
    Ok(Review {
        target: target.to_path_buf(),
        identity: pinned,
        programs,
    })
}

impl Review {
    pub fn process_ids(&self) -> Vec<u32> {
        self.programs
            .iter()
            .map(|(info, _)| info.Process.dwProcessId)
            .collect()
    }

    pub fn labels(&self) -> Vec<String> {
        self.programs.iter().map(|(info, _)| label(info)).collect()
    }

    pub fn close(&self, force: bool) -> Result<CloseReport, String> {
        self.close_using(
            force,
            |target| inspect(target, &CancelToken::default()).map_err(|error| error.to_string()),
            |programs, force| {
                let session = Session::new()?;
                // Register immutable process identities, not a path whose new holders could
                // otherwise be added by RmShutdown's automatic fresh resource lookup.
                // SAFETY: the bounded unique-process array is retained for registration.
                let result = checked(unsafe {
                    RmRegisterResources(session.id(), None, Some(programs), None)
                }).and_then(|()| {
                    let flags = if force { RmForceShutdown.0 as u32 } else { 0 };
                    // SAFETY: only this session's original verified processes are registered.
                    match unsafe { RmShutdown(session.id(), flags, None) }.0 {
                        0 => Ok(()),
                        350 | 351 => Err(if force {
                            "Some reviewed programs couldn't be ended.".into()
                        } else {
                            "Some reviewed programs didn't close; save their work or explicitly choose End programs.".into()
                        }),
                        1223 => Err("Windows cancelled the program-close request.".into()),
                        status => Err(format!(
                            "Windows couldn't close the reviewed programs: {}",
                            std::io::Error::from_raw_os_error(status as i32)
                        )),
                    }
                });
                finished(result, session.finish())
            },
        )
    }

    fn close_using(
        &self,
        force: bool,
        current: impl FnOnce(&Path) -> Result<Vec<RM_PROCESS_INFO>, String>,
        dispatch: impl FnOnce(&[RM_UNIQUE_PROCESS], bool) -> Result<(), String>,
    ) -> Result<CloseReport, String> {
        self.check_file()?;
        let current = current(&self.target)?;
        self.check_file()?;
        let reviewed: HashSet<_> = self
            .programs
            .iter()
            .map(|(info, _)| unique(&info.Process))
            .collect();
        let mut active = HashSet::new();
        for info in &current {
            admissible(info)?;
            let identity = unique(&info.Process);
            if !reviewed.contains(&identity) {
                return Err(
                    "A different program now holds this file. Review again; none were closed."
                        .into(),
                );
            }
            active.insert(identity);
        }
        let targets: Vec<_> = self
            .programs
            .iter()
            .filter(|(info, _)| active.contains(&unique(&info.Process)))
            .collect();
        let identities: Vec<_> = targets.iter().map(|(info, _)| info.Process).collect();
        let mut errors = Vec::new();
        if !identities.is_empty()
            && let Err(error) = dispatch(&identities, force)
        {
            errors.push(format!(
                "{error} Effects may be partial; the request is not replayed."
            ));
        }
        let mut stopped = 0;
        for (info, process) in targets {
            match process.poll() {
                Ok(Some(_)) => stopped += 1,
                Ok(None) => errors.push(format!("{} has not actually exited.", label(info))),
                Err(error) => errors.push(format!("{} exit is unconfirmed: {error}", label(info))),
            }
        }
        if let Err(error) = self.check_file() {
            errors.push(format!(
                "{error} Any completed program closures remain completed."
            ));
        }
        Ok(CloseReport {
            stopped,
            error: (!errors.is_empty()).then(|| errors.join("\n")),
        })
    }

    fn check_file(&self) -> Result<(), String> {
        if same_entry(&self.target, self.identity)? {
            Ok(())
        } else {
            Err("The reviewed file was replaced; no replacement program request was made.".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        os::windows::fs::OpenOptionsExt,
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-program-review-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            for name in ["file.txt", "original.txt"] {
                let target = self.0.join(name);
                if let Err(error) = fs::remove_file(&target)
                    && error.kind() != std::io::ErrorKind::NotFound
                {
                    eprintln!(
                        "Owned program fixture cleanup failed at {}: {error}",
                        target.display()
                    );
                }
            }
            if let Err(error) = fs::remove_dir(&self.0) {
                eprintln!(
                    "Owned program fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        }
    }

    #[test]
    fn cancelled_review_never_inspects_an_unstarted_target() {
        let cancel = CancelToken::default();
        cancel.cancel();
        assert!(matches!(
            review(Path::new(r"unstarted\invalid-target"), &cancel),
            Err(LookupError::Cancelled)
        ));
    }

    #[test]
    fn native_metadata_reference_does_not_invent_a_lock_holder() {
        let temp = Temp::new();
        let target = temp.0.join("file.txt");
        fs::write(&target, b"original").unwrap();
        let programs = holders(&target, &CancelToken::default()).unwrap();
        assert!(
            !programs
                .iter()
                .any(|program| program.ends_with(&format!("(PID {})", std::process::id()))),
            "Our read-only metadata reference became a reported lock holder"
        );
        assert_eq!(fs::read(target).unwrap(), b"original");
    }

    #[test]
    fn owned_exclusive_lock_probe_entry() {
        let Some(root) = std::env::var_os("LUCIS_OWNED_LOCK_PROBE") else {
            return;
        };
        let root = PathBuf::from(root);
        let _file = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(root.join("file.txt"))
            .unwrap();
        fs::write(root.join("ready.tmp"), std::process::id().to_string()).unwrap();
        fs::rename(root.join("ready.tmp"), root.join("ready")).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        while !root.join("release").exists() {
            assert!(
                std::time::Instant::now() < deadline,
                "Missing owned locker release"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    #[test]
    fn external_exclusive_locker_is_reviewed_without_reporting_our_identity_check() {
        use std::{
            os::windows::process::CommandExt,
            process::{Command, Stdio},
            time::{Duration, Instant},
        };

        struct Locker {
            process: OwnedProcess,
            release: PathBuf,
        }
        impl Drop for Locker {
            fn drop(&mut self) {
                if let Err(error) = fs::write(&self.release, b"release") {
                    eprintln!("Owned locker release failed: {error}");
                }
                let deadline = Instant::now() + Duration::from_secs(10);
                while matches!(self.process.poll(), Ok(None)) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(10));
                }
                match self.process.poll() {
                    Ok(Some(_)) => {}
                    result => {
                        eprintln!("Owned locker cleanup did not confirm exit: {result:?}");
                        self.process.terminate().unwrap();
                        self.process.wait().unwrap();
                    }
                }
            }
        }

        let temp = crate::testutil::Temp::new();
        let target = temp.0.join("file.txt");
        fs::write(&target, b"original").unwrap();
        let child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "fs::locks::tests::owned_exclusive_lock_probe_entry",
                "--nocapture",
            ])
            .env("LUCIS_OWNED_LOCK_PROBE", &temp.0)
            .creation_flags(crate::process::CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let child_id = child.id();
        let locker = Locker {
            process: OwnedProcess::from_child(child),
            release: temp.0.join("release"),
        };
        let deadline = Instant::now() + Duration::from_secs(10);
        while !temp.0.join("ready").exists() {
            assert!(
                locker.process.is_running().unwrap(),
                "Owned locker exited before ready"
            );
            assert!(
                Instant::now() < deadline,
                "Owned locker did not become ready"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fs::read_to_string(temp.0.join("ready")).unwrap(),
            child_id.to_string()
        );
        let cancel = CancelToken::default();
        let reference = FileReference::open(&target).unwrap();
        assert_eq!(
            reference
                .move_at_no_replace(&target, &temp.0.join("moved.txt"))
                .unwrap_err()
                .raw_os_error(),
            Some(32)
        );
        drop(reference);
        let programs = holders(&target, &cancel).unwrap();
        assert!(
            programs
                .iter()
                .any(|label| label.ends_with(&format!("(PID {child_id})"))),
            "{programs:?}"
        );
        assert!(
            !programs
                .iter()
                .any(|label| label.ends_with(&format!("(PID {})", std::process::id()))),
            "{programs:?}"
        );
        let reviewed = review(&target, &cancel).unwrap();
        assert!(reviewed.process_ids().contains(&child_id));
        assert!(
            !reviewed.process_ids().contains(&std::process::id()),
            "Our own identity check was reported as a lock holder"
        );
        assert!(!temp.0.join("moved.txt").exists());
        assert!(locker.process.is_running().unwrap());
        fs::write(&locker.release, b"release").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while locker.process.poll().unwrap().is_none() {
            assert!(
                Instant::now() < deadline,
                "Owned locker did not exit naturally"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(locker.process.wait().unwrap(), 0);
        assert_eq!(fs::read(target).unwrap(), b"original");
    }

    #[test]
    fn native_read_only_lookup_identifies_our_own_exclusive_file_handle() {
        let temp = Temp::new();
        let target = temp.0.join("file.txt");
        fs::write(&target, b"original").unwrap();
        let file = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&target)
            .unwrap();
        let programs = holders(&target, &CancelToken::default()).unwrap();
        assert!(
            programs
                .iter()
                .any(|program| program.ends_with(&format!("(PID {})", std::process::id()))),
            "Restart Manager did not identify our owned file handle"
        );
        let error = review(&target, &CancelToken::default())
            .err()
            .unwrap()
            .to_string();
        assert!(
            error.contains("is this app") && error.contains("No programs were closed"),
            "{error}"
        );
        drop(file);
        assert_eq!(fs::read(target).unwrap(), b"original");
    }

    #[test]
    fn replaced_file_rejects_close_before_any_program_lookup_or_dispatch() {
        let temp = Temp::new();
        let target = temp.0.join("file.txt");
        fs::write(&target, b"original").unwrap();
        let reviewed = Review {
            target: target.clone(),
            identity: FileReference::open(&target).unwrap().identity(),
            programs: Vec::new(),
        };
        fs::rename(&target, temp.0.join("original.txt")).unwrap();
        fs::write(&target, b"replacement").unwrap();
        assert!(
            reviewed
                .close_using(
                    true,
                    |_| panic!("a replacement must not be inspected"),
                    |_, _| panic!("a replacement's programs must not be closed"),
                )
                .is_err()
        );
        assert_eq!(fs::read(&target).unwrap(), b"replacement");
        assert_eq!(fs::read(temp.0.join("original.txt")).unwrap(), b"original");
    }

    #[test]
    fn newly_discovered_program_is_never_added_to_the_confirmed_close_request() {
        let temp = Temp::new();
        let target = temp.0.join("file.txt");
        fs::write(&target, b"original").unwrap();
        let reviewed = Review {
            target: target.clone(),
            identity: FileReference::open(&target).unwrap().identity(),
            programs: Vec::new(),
        };
        let info = RM_PROCESS_INFO {
            Process: RM_UNIQUE_PROCESS {
                dwProcessId: std::process::id().wrapping_add(1),
                ProcessStartTime: windows::Win32::Foundation::FILETIME {
                    dwLowDateTime: 1,
                    dwHighDateTime: 0,
                },
            },
            ..Default::default()
        };
        let error = reviewed
            .close_using(
                false,
                |_| Ok(vec![info]),
                |_, _| panic!("an unreviewed program must not be closed"),
            )
            .err()
            .unwrap();
        assert!(error.contains("different program"));
        assert_eq!(fs::read(target).unwrap(), b"original");
    }

    #[test]
    fn nul_and_literal_aliases_fail_before_native_program_review() {
        let temp = Temp::new();
        let target = temp.0.join("file.txt");
        fs::write(&target, b"original").unwrap();
        let cancel = CancelToken::default();
        for path in [
            PathBuf::from(format!("{}\0other", target.display())),
            temp.0.join("file.txt. "),
        ] {
            assert!(review(&path, &cancel).is_err());
        }
        assert_eq!(fs::read(target).unwrap(), b"original");
    }
}
