use super::VERSION;
use lucis_rover_platform::{
    fs::{open_snapshot, read_bounded},
    process,
};
use std::{
    path::{Path, PathBuf},
    process::{Command, Output},
    time::{Duration, Instant},
};

pub(super) const MANIFEST_LIMIT: usize = process::MAX_OUTPUT;

pub(super) fn read_local(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
    let read = || {
        let file = open_snapshot(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.len() > limit as u64 {
            return Err(std::io::Error::other(format!(
                "The update source must be a regular file within the {limit}-byte read limit."
            )));
        }
        read_bounded(file, limit as u64)
    };
    read().map_err(|error| format!("Couldn't read {}: {error}", path.display()))
}

pub(crate) fn download(url: &str, secs: u64, limit: usize) -> Result<Vec<u8>, String> {
    download_using(url, secs, limit, |command, remaining, limit| {
        process::capture_bytes(command, remaining, None, limit).map_err(|error| error.to_string())
    })
}

/// Windows' own curl, by full path, so a `curl.exe` next to the app or earlier on `PATH` is
/// never run (the Markdown image loader does the same).
fn system_curl() -> Result<PathBuf, String> {
    let system =
        std::env::var_os("SystemRoot").ok_or("Windows system directory is unavailable.")?;
    Ok(PathBuf::from(system).join(r"System32\curl.exe"))
}

fn download_using(
    url: &str,
    secs: u64,
    limit: usize,
    mut capture: impl FnMut(&mut Command, Duration, usize) -> Result<Output, String>,
) -> Result<Vec<u8>, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) || url.contains('\0') {
        return Err("Update downloads require an HTTP or HTTPS URL without NUL.".into());
    }
    let curl = system_curl()?;
    let started = Instant::now();
    let timeout = Duration::from_secs(secs);
    for attempt in 0..3 {
        let remaining = timeout.saturating_sub(started.elapsed());
        if remaining.is_zero() {
            return Err("The update download deadline expired.".into());
        }
        let mut command = Command::new(&curl);
        command
            .args([
                "--disable",
                "-fsSL",
                "--globoff",
                "--proto",
                "=http,https",
                "--proto-redir",
                "=http,https",
                "--connect-timeout",
                "20",
                "--output",
                "-",
                "--max-filesize",
            ])
            .arg(limit.to_string())
            .arg("-A")
            .arg(format!("LucisRover/{VERSION}"));
        if url.starts_with("https://api.github.com/") {
            command.args(["-H", "Accept: application/vnd.github+json"]);
        }
        command.arg("--").arg(url);
        let output = capture(&mut command, remaining, limit)?;
        if output.status.success() {
            return Ok(output.stdout);
        }
        if attempt == 2 {
            let message = String::from_utf8_lossy(&output.stderr[..output.stderr.len().min(4096)]);
            return Err(curl_failure(output.status.code(), message.trim()));
        }
        // Retrying stdout inside curl can concatenate a partial body. Each attempt owns
        // fresh capture buffers and shares the original deadline instead.
        let delay = Duration::from_secs(attempt + 1);
        if timeout.saturating_sub(started.elapsed()) <= delay {
            return Err(format!(
                "{} Its retry deadline expired.",
                curl_failure(output.status.code(), "")
            ));
        }
        drop(output);
        std::thread::sleep(delay);
    }
    unreachable!("the final download attempt always returns")
}

/// The same downloader reads release information and update packages, so the message names the
/// request generically. Network failures say so in plain words before curl's own text.
fn curl_failure(code: Option<i32>, detail: &str) -> String {
    let what = match code {
        // Couldn't resolve proxy or host, couldn't connect, timed out.
        Some(5 | 6 | 7 | 28) => {
            "Couldn't reach the server. Check the internet connection.".to_owned()
        }
        Some(code) => format!("The download failed (curl exit code {code})."),
        None => "The download was stopped.".to_owned(),
    };
    if detail.is_empty() {
        what
    } else {
        format!("{what} {detail}")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn network_failures_are_named_in_plain_words() {
        let offline =
            super::curl_failure(Some(6), "curl: (6) Could not resolve host: api.github.com");
        assert!(offline.starts_with("Couldn't reach the server. Check the internet connection."));
        assert!(offline.ends_with("Could not resolve host: api.github.com"));
        for code in [5, 7, 28] {
            assert!(super::curl_failure(Some(code), "").starts_with("Couldn't reach"));
        }
        assert_eq!(
            super::curl_failure(Some(22), ""),
            "The download failed (curl exit code 22)."
        );
        assert!(!super::curl_failure(None, "").contains("Update download"));
    }

    use super::*;
    use std::os::windows::process::ExitStatusExt;

    #[test]
    fn downloads_run_windows_own_curl_by_full_path() {
        let result = download_using(
            "https://example.invalid/package.zip",
            10,
            1024,
            |command, _, _| {
                let program = Path::new(command.get_program());
                assert!(program.is_absolute(), "curl must be run by full path");
                let system = std::env::var_os("SystemRoot").unwrap();
                assert_eq!(program, Path::new(&system).join(r"System32\curl.exe"));
                Err("stop".into())
            },
        );
        assert!(result.is_err());
    }

    #[test]
    fn binary_retry_discards_partial_output_and_never_uses_writable_curl_paths() {
        let mut calls = 0;
        let result = download_using(
            "https://example.invalid/package.zip",
            10,
            1024,
            |command, timeout, limit| {
                let arguments: Vec<_> = command.get_args().collect();
                assert_eq!(
                    arguments.first().unwrap(),
                    &std::ffi::OsStr::new("--disable")
                );
                assert!(
                    arguments
                        .windows(2)
                        .any(|pair| pair[0] == "--output" && pair[1] == "-")
                );
                assert!(!arguments.iter().any(|arg| *arg == "--retry"));
                assert_eq!(arguments[arguments.len() - 2], "--");
                assert!(timeout <= Duration::from_secs(10));
                assert_eq!(limit, 1024);
                calls += 1;
                Ok(Output {
                    status: std::process::ExitStatus::from_raw(if calls == 1 { 18 } else { 0 }),
                    stdout: if calls == 1 {
                        b"partial".to_vec()
                    } else {
                        b"PK\0\xffbody".to_vec()
                    },
                    stderr: b"owned partial transfer".to_vec(),
                })
            },
        )
        .unwrap();
        assert_eq!(result, b"PK\0\xffbody");
        assert_eq!(calls, 2);
    }

    #[test]
    fn invalid_urls_and_unconfirmed_process_capture_never_retry() {
        for url in [
            "--output=foreign",
            "file:///C:/unowned",
            "https://example.invalid/\0",
        ] {
            assert!(
                download_using(url, 10, 1024, |_, _, _| panic!(
                    "invalid URL was dispatched"
                ))
                .is_err()
            );
        }
        let mut calls = 0;
        let error = download_using("http://example.invalid/package", 10, 1024, |_, _, _| {
            calls += 1;
            Err("owned capture output limit or cleanup failure".into())
        })
        .unwrap_err();
        assert!(error.contains("owned capture"));
        assert_eq!(calls, 1);
    }

    #[test]
    fn owned_loopback_curl_preserves_binary_bytes_without_download_files() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
            thread,
        };
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/owned.zip", listener.local_addr().unwrap());
        let worker = thread::spawn(move || -> Result<(), String> {
            let deadline = Instant::now() + Duration::from_secs(8);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        if Instant::now() >= deadline {
                            return Err("The owned loopback source was not requested.".into());
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => return Err(error.to_string()),
                }
            };
            // Accepted sockets inherit the listener's non-blocking mode on Windows.
            stream
                .set_nonblocking(false)
                .map_err(|error| error.to_string())?;
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .map_err(|error| error.to_string())?;
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .map_err(|error| error.to_string())?;
            let mut request = Vec::new();
            let mut chunk = [0; 512];
            while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let count = stream.read(&mut chunk).map_err(|error| error.to_string())?;
                if count == 0 || request.len() + count > 8192 {
                    return Err("The owned loopback request was incomplete or oversized.".into());
                }
                request.extend_from_slice(&chunk[..count]);
            }
            let body = b"PK\0\xffowned binary";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream
                .write_all(header.as_bytes())
                .and_then(|()| stream.write_all(body))
                .map_err(|error| error.to_string())
        });
        let result = download_using(&url, 12, 4096, |command, remaining, limit| {
            command.env("NO_PROXY", "127.0.0.1");
            process::capture_bytes(command, remaining, None, limit)
                .map_err(|error| error.to_string())
        });
        let served = worker.join().unwrap();
        assert!(served.is_ok(), "{served:?}; client: {result:?}");
        assert_eq!(result.unwrap(), b"PK\0\xffowned binary");
    }
}
