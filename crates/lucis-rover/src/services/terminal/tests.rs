use super::*;
use std::{
    io,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};

fn wake() -> Wake {
    Wake::new(|_| {})
}

fn until(session: &mut Session, done: impl Fn(&Session) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        session.poll();
        if done(session) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "Terminal did not settle: {:?}",
            session.error()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

struct Release(SyncSender<()>);

impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.try_send(());
    }
}

struct ChannelReader {
    input: Receiver<Vec<u8>>,
    pending: Vec<u8>,
    offset: usize,
}

impl Read for ChannelReader {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if self.offset == self.pending.len() {
            self.pending = match self.input.recv() {
                Ok(bytes) => bytes,
                Err(_) => return Ok(0),
            };
            self.offset = 0;
        }
        let count = output.len().min(self.pending.len() - self.offset);
        output[..count].copy_from_slice(&self.pending[self.offset..self.offset + count]);
        self.offset += count;
        Ok(count)
    }
}

struct Probe {
    output: mpsc::Sender<Vec<u8>>,
    written: Arc<Mutex<Vec<u8>>>,
    exit: Arc<Mutex<Option<u32>>>,
    closed: Arc<AtomicBool>,
    fail_close: Arc<AtomicBool>,
    spawned: Arc<AtomicBool>,
}

struct FakeConsole {
    output: mpsc::Sender<Vec<u8>>,
    closed: Arc<AtomicBool>,
    fail_close: Arc<AtomicBool>,
}

impl Console for FakeConsole {
    fn resize(&self, _: u16, _: u16) -> Completion {
        Ok(())
    }

    fn close(&mut self) -> Completion {
        if self.fail_close.swap(false, Ordering::AcqRel) {
            return Err("owned console close failed".into());
        }
        self.closed.store(true, Ordering::Release);
        let _ = self.output.send(Vec::new());
        Ok(())
    }
}

struct FakeProcess(Arc<Mutex<Option<u32>>>);

impl Process for FakeProcess {
    fn poll(&self) -> Result<Option<u32>, String> {
        Ok(*self.0.lock().unwrap())
    }

    fn terminate(&self) -> Completion {
        *self.0.lock().unwrap() = Some(1);
        Ok(())
    }

    fn wait(&self) -> Result<u32, String> {
        self.0
            .lock()
            .unwrap()
            .ok_or_else(|| "owned process is still live".into())
    }
}

struct CaptureWriter {
    output: Arc<Mutex<Vec<u8>>>,
    hold: Option<(SyncSender<()>, Receiver<()>)>,
}

impl Write for CaptureWriter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if let Some((ready, release)) = self.hold.take() {
            ready.send(()).unwrap();
            release.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        self.output.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn opened(hold: Option<(SyncSender<()>, Receiver<()>)>, fail_spawn: bool) -> (Opened, Probe) {
    let (output, input) = mpsc::channel();
    let written = Arc::new(Mutex::new(Vec::new()));
    let exit = Arc::new(Mutex::new(None));
    let closed = Arc::new(AtomicBool::new(false));
    let fail_close = Arc::new(AtomicBool::new(false));
    let spawned = Arc::new(AtomicBool::new(false));
    let starting = spawned.clone();
    let process = exit.clone();
    (
        Opened {
            console: Box::new(FakeConsole {
                output: output.clone(),
                closed: closed.clone(),
                fail_close: fail_close.clone(),
            }),
            reader: Box::new(ChannelReader {
                input,
                pending: Vec::new(),
                offset: 0,
            }),
            writer: Box::new(CaptureWriter {
                output: written.clone(),
                hold,
            }),
            spawn: Box::new(move || {
                starting.store(true, Ordering::Release);
                if fail_spawn {
                    Err("owned shell startup failed".into())
                } else {
                    Ok(Arc::new(FakeProcess(process)))
                }
            }),
            shell: Shell::Cmd,
        },
        Probe {
            output,
            written,
            exit,
            closed,
            fail_close,
            spawned,
        },
    )
}

#[test]
fn close_during_startup_does_not_start_a_shell_or_report_a_false_failure() {
    let (ready, entered) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let (open, probe) = opened(None, false);
    let mut session = Session::spawn_using(8, 80, &wake(), move || {
        ready.send(()).unwrap();
        released.recv_timeout(Duration::from_secs(10)).unwrap();
        Ok(open)
    })
    .unwrap();
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let release = Release(release);
    session.request_close();
    session.keep_running();
    session.poll();
    assert!(session.is_busy() && session.stopping());
    drop(release);
    until(&mut session, Session::removable);
    assert!(session.error().is_none());
    assert!(!probe.spawned.load(Ordering::Acquire));
    assert!(probe.closed.load(Ordering::Acquire));
}

#[test]
fn close_receipt_waits_for_actual_worker_exit_and_keep_running_retains_it() {
    let (ready, wait) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let released = Arc::new(Mutex::new(released));
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-terminal-close-"))
        {
            ready.send(()).unwrap();
            released
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
        }
    });
    let (open, probe) = opened(None, false);
    let mut session = Session::spawn_using(8, 80, &wake, move || Ok(open)).unwrap();
    until(&mut session, |session| session.start.is_none());
    session.request_close();
    session.poll();
    wait.recv_timeout(Duration::from_secs(10)).unwrap();
    let release = Release(release);
    session.keep_running();
    session.poll();
    assert!(probe.closed.load(Ordering::Acquire));
    assert!(session.stopping() && session.is_busy());
    assert!(!session.removable());
    assert_eq!(*probe.exit.lock().unwrap(), Some(1));
    drop(release);
    until(&mut session, Session::removable);
}

#[test]
fn reader_eof_is_not_original_process_exit() {
    let (open, probe) = opened(None, false);
    let mut session = Session::spawn_using(8, 80, &wake(), move || Ok(open)).unwrap();
    until(&mut session, |session| session.start.is_none());
    probe.output.send(Vec::new()).unwrap();
    until(&mut session, |session| {
        session.shared.owned().reader.is_none()
    });
    assert!(!session.exited());
    assert!(session.is_busy());
    session.request_close();
    until(&mut session, Session::removable);
    assert!(session.exited());
}

#[test]
fn bounded_input_and_blocked_writer_do_not_release_the_old_session() {
    let (ready, entered) = mpsc::sync_channel(1);
    let (release, released) = mpsc::sync_channel(1);
    let (open, probe) = opened(Some((ready, released)), false);
    let mut session = Session::spawn_using(8, 80, &wake(), move || Ok(open)).unwrap();
    until(&mut session, |session| session.start.is_none());
    session.send(b"first").unwrap();
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    let release = Release(release);
    for _ in 0..16 {
        session.send(b"queued-command").unwrap();
    }
    assert!(session.send(b"not-queued").unwrap_err().contains("full"));
    assert!(session.send(&vec![0; INPUT_LIMIT + 1]).is_err());
    assert!(session.poll().failed);
    session.request_close();
    until(&mut session, |session| {
        session.shared.owned().console_closed && session.close.is_none()
    });
    assert!(session.is_busy() && !session.removable());
    drop(release);
    until(&mut session, Session::removable);
    assert_eq!(&*probe.written.lock().unwrap(), b"first");
}

#[test]
fn read_wake_failure_keeps_draining_and_cursor_replies_use_the_writer() {
    let first = Arc::new(AtomicBool::new(true));
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-terminal-read-"))
            && first.swap(false, Ordering::AcqRel)
        {
            panic!("owned read wake failed");
        }
    });
    let (open, probe) = opened(None, false);
    let mut session = Session::spawn_using(8, 80, &wake, move || Ok(open)).unwrap();
    until(&mut session, |session| session.start.is_none());
    probe.output.send(b"hello\x1b[6n".to_vec()).unwrap();
    until(&mut session, |session| {
        session
            .error()
            .is_some_and(|error| error.contains("owned read wake failed"))
    });
    probe
        .output
        .send(b"\r\nafter wake failure".to_vec())
        .unwrap();
    until(&mut session, |session| {
        session
            .parser
            .lock()
            .unwrap()
            .screen()
            .contents()
            .contains("after wake failure")
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while probe.written.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(&*probe.written.lock().unwrap(), b"\x1b[1;6R");
    session.request_close();
    until(&mut session, Session::removable);
    assert!(
        session
            .error()
            .unwrap()
            .contains("Output continues draining")
    );
}

#[test]
fn failed_startup_and_close_retain_resources_until_explicit_retry() {
    let (open, probe) = opened(None, true);
    let mut session = Session::spawn_using(8, 80, &wake(), move || Ok(open)).unwrap();
    until(&mut session, |session| session.start.is_none());
    assert!(
        session
            .error()
            .unwrap()
            .contains("owned shell startup failed")
    );
    assert!(session.is_busy());
    assert!(session.send(b"must-not-run").is_err());
    session.poll();
    probe.fail_close.store(true, Ordering::Release);
    session.request_close();
    until(&mut session, |session| session.close_failed);
    assert!(!probe.closed.load(Ordering::Acquire));
    assert!(session.is_busy());
    session.keep_running();
    session.poll();
    assert!(!probe.closed.load(Ordering::Acquire));
    session.request_close();
    until(&mut session, Session::removable);
    assert!(probe.written.lock().unwrap().is_empty());
}

#[test]
fn late_close_failure_preserves_known_release_without_automatic_restart() {
    let wake = Wake::new(|_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-terminal-close-"))
        {
            panic!("owned late close wake");
        }
    });
    let (open, probe) = opened(None, false);
    let mut session = Session::spawn_using(8, 80, &wake, move || Ok(open)).unwrap();
    until(&mut session, |session| session.start.is_none());
    session.request_close();
    until(&mut session, |session| !session.is_busy());
    assert!(probe.closed.load(Ordering::Acquire));
    assert!(session.error().unwrap().contains("owned late close wake"));
    assert!(!session.removable());
    session.keep_running();
    assert!(!session.removable());
    session.request_close();
    session.poll();
    assert!(session.removable());
}

#[test]
fn native_console_uses_only_bounded_owned_cmd_without_profiles() {
    let executable = std::env::current_exe().unwrap();
    assert!(
        !executable.parent().unwrap().join("conpty.dll").exists(),
        "Do not load a sidecar ConPTY DLL in the owned native probe."
    );
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    let mut command = std::process::Command::new(&executable);
    command
        .args([
            "--exact",
            "services::terminal::tests::owned_native_console_probe",
            "--ignored",
            "--nocapture",
        ])
        .env("LUCIS_ROVER_TERMINAL_PROBE", "1")
        .env("PATH", &system)
        .current_dir(&system);
    let output = lucis_rover_platform::process::capture(
        &mut command,
        Duration::from_secs(20),
        None,
        64 * 1024,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "Owned native ConPTY probe failed:\n{}\n{}",
        output.stdout,
        output.stderr
    );
    assert!(
        output
            .stdout
            .contains("OWNED_TERMINAL_PROBE_EXIT_259_CLOSED")
    );
}

#[test]
fn invalid_native_working_directory_fails_before_console_or_shell_startup() {
    let error = backend::open(None, Path::new("C:\\folder\0alias"), 8, 80)
        .err()
        .expect("NUL must fail before opening a console");
    assert!(error.contains("Invalid terminal working directory"));
}

#[test]
#[ignore = "Run only through its bounded parent, in System32, with an owned CMD /d"]
fn owned_native_console_probe() {
    assert_eq!(
        std::env::var("LUCIS_ROVER_TERMINAL_PROBE").as_deref(),
        Ok("1")
    );
    let system = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
    assert_eq!(std::env::current_dir().unwrap(), system);
    let mut command = portable_pty::CommandBuilder::new(system.join("cmd.exe"));
    command.args(["/d", "/q"]);
    command.cwd(&system);
    let mut session = Session::spawn_using(12, 100, &wake(), move || {
        backend::open_command(command, Shell::Cmd, 12, 100)
    })
    .unwrap();
    until(&mut session, |session| session.start.is_none());
    assert!(session.error().is_none(), "{:?}", session.error());
    session.send(b"echo owned_^console_reply\r").unwrap();
    until(&mut session, |session| {
        session
            .parser
            .lock()
            .unwrap()
            .screen()
            .contents()
            .contains("owned_console_reply")
    });
    session.send(b"exit /b 259\r").unwrap();
    until(&mut session, Session::exited);
    assert_eq!(session.shared.owned().exit, Some(259));
    session.request_close();
    until(&mut session, Session::removable);
    assert_eq!(
        session
            .shared
            .owned()
            .process
            .as_ref()
            .unwrap()
            .poll()
            .unwrap(),
        Some(259)
    );
    assert!(session.error().is_none(), "{:?}", session.error());
    println!("OWNED_TERMINAL_PROBE_EXIT_259_CLOSED");
}
