use std::{
    io::Read,
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

pub(crate) const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs a command without a console window and returns its stdout, failing on a non-zero exit
/// or after `secs` seconds.
pub(crate) fn output(cmd: &mut Command, secs: u64) -> Result<String, String> {
    let mut child = cmd
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't start {:?}: {e}", cmd.get_program()))?;
    let read = |r: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut b = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|r| Box::new(r) as _));
    let err = read(child.stderr.take().map(|r| Box::new(r) as _));
    let started = Instant::now();
    let status = loop {
        if let Ok(Some(st)) = child.try_wait() {
            break Some(st);
        }
        if started.elapsed() > Duration::from_secs(secs) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let (out, err) = (
        out.join().unwrap_or_default(),
        err.join().unwrap_or_default(),
    );
    match status {
        Some(st) if st.success() => Ok(out),
        Some(st) => {
            let msg = if err.trim().is_empty() { &out } else { &err };
            let last = msg
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty() && !l.chars().all(|c| "-\\|/ ".contains(c)))
                .unwrap_or("");
            Err(if last.is_empty() {
                format!("It failed (exit code {}).", st.code().unwrap_or(-1))
            } else {
                last.to_owned()
            })
        }
        None => Err("It took too long and was stopped.".into()),
    }
}
