use std::{path::Path, sync::Arc};

use lucis_rover_platform::process::OwnedProcess;
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use super::{Completion, Console, Opened, Process};

struct NativeConsole {
    master: Option<Box<dyn MasterPty + Send>>,
}

impl Console for NativeConsole {
    fn resize(&self, rows: u16, cols: u16) -> Completion {
        self.master
            .as_ref()
            .ok_or_else(|| "The native terminal console is closed.".to_owned())?
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|error| format!("Terminal resize failed: {error}"))
    }

    fn close(&mut self) -> Completion {
        drop(self.master.take());
        Ok(())
    }
}

struct NativeProcess {
    original: Box<dyn Child + Send + Sync>,
    process: Result<OwnedProcess, String>,
}

fn capture(original: &dyn Child) -> Result<OwnedProcess, String> {
    let handle = original.as_raw_handle().ok_or_else(|| {
        "The native terminal did not expose its original process handle.".to_owned()
    })?;
    let pid = original
        .process_id()
        .ok_or_else(|| "The native terminal process ID is unavailable.".to_owned())?;
    OwnedProcess::duplicate(handle, pid).map_err(|error| error.to_string())
}

impl NativeProcess {
    fn with_process<T>(
        &self,
        work: impl FnOnce(&OwnedProcess) -> Result<T, String>,
    ) -> Result<T, String> {
        match &self.process {
            Ok(process) => work(process),
            Err(original_error) => {
                let process = capture(self.original.as_ref())
                    .map_err(|error| format!("{original_error}; retained-handle retry: {error}"))?;
                work(&process)
            }
        }
    }
}

impl Process for NativeProcess {
    fn poll(&self) -> Result<Option<u32>, String> {
        self.with_process(|process| process.poll().map_err(|error| error.to_string()))
    }

    fn terminate(&self) -> Completion {
        self.with_process(|process| process.terminate().map_err(|error| error.to_string()))
    }

    fn wait(&self) -> Result<u32, String> {
        self.with_process(|process| process.wait().map_err(|error| error.to_string()))
    }
}

pub(super) fn open(cwd: &Path, rows: u16, cols: u16) -> Result<Opened, String> {
    let cwd = lucis_rover_platform::wstr::wide_path_checked(cwd)
        .map_err(|error| format!("Invalid terminal working directory: {error}"))?;
    let cwd = lucis_rover_platform::wstr::from_wide_os(&cwd);
    // PowerShell 7 where it is installed on `PATH`, otherwise Windows PowerShell. Both are
    // started by full path, so a copy next to the app is never run.
    let pwsh = std::env::var_os("PATH").and_then(|path| {
        std::env::split_paths(&path)
            .map(|dir| dir.join("pwsh.exe"))
            .find(|exe| exe.is_absolute() && exe.is_file())
    });
    let (shell, program) = match pwsh {
        Some(pwsh) => ("pwsh.exe", pwsh),
        None => (
            "powershell.exe",
            crate::platform::system_info::system_tool(
                crate::platform::system_info::SystemTool::PowerShell,
            )?,
        ),
    };
    let mut command = CommandBuilder::new(program);
    command.arg("-NoLogo");
    command.cwd(&cwd);
    open_command(command, shell, rows, cols)
}

pub(super) fn open_command(
    command: CommandBuilder,
    shell: &'static str,
    rows: u16,
    cols: u16,
) -> Result<Opened, String> {
    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|error| format!("Couldn't open a terminal console: {error}"))?;
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|error| format!("Couldn't create a terminal reader: {error}"))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|error| format!("Couldn't create a terminal writer: {error}"))?;
    Ok(Opened {
        console: Box::new(NativeConsole {
            master: Some(pair.master),
        }),
        reader,
        writer,
        spawn: Box::new(move || {
            let original = pair
                .slave
                .spawn_command(command)
                .map_err(|error| format!("Couldn't start {shell}: {error}"))?;
            let process = capture(original.as_ref());
            Ok(Arc::new(NativeProcess { original, process }))
        }),
        shell,
    })
}
