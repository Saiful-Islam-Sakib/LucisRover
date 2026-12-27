use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    process::Command,
    time::{Duration, Instant},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use lucis_rover_platform::tcp;
use serde::{Deserialize, de::DeserializeOwned};

const USER: &str = "lucis-rover";
const TIMEOUT: Duration = Duration::from_secs(3);
const MAX_HEADERS: usize = 8 * 1024;
const MAX_BODY: usize = 64 * 1024;

#[derive(Deserialize)]
pub(super) struct Snapshot {
    #[serde(rename = "diskCache")]
    pub cache: Cache,
    pub opt: Options,
}

#[derive(Deserialize)]
pub(super) struct Cache {
    #[serde(rename = "uploadsQueued")]
    pub queued: u64,
    #[serde(rename = "uploadsInProgress")]
    pub uploading: u64,
    #[serde(rename = "erroredFiles")]
    pub errored: u64,
    #[serde(rename = "outOfSpace")]
    pub out_of_space: bool,
}

#[derive(Deserialize)]
pub(super) struct Options {
    #[serde(rename = "ReadOnly")]
    pub read_only: bool,
}

pub(super) enum Stop {
    Pending { queued: u64, uploading: u64 },
    Requested,
}

pub(super) trait Api {
    fn snapshot(&mut self) -> Result<Snapshot, String>;
    fn quit(&mut self) -> Result<(), String>;
    fn quit_started(&self) -> bool;
}

/// Asks rclone to stop once its upload cache is clean and drained. rclone can't tell whether a
/// program still has a file open for writing on a writable drive, so that needs
/// `accept_open_writers`: the user's explicit "Disconnect anyway", or a drive that never appeared.
pub(super) fn stop(
    api: &mut impl Api,
    read_only: bool,
    accept_open_writers: bool,
) -> Result<Stop, String> {
    if api.quit_started() {
        return Ok(Stop::Requested);
    }
    let snapshot = api.snapshot()?;
    if (!read_only || !snapshot.opt.read_only) && !accept_open_writers {
        return Err(format!(
            "Still connected: Lucis Rover can't tell whether a program has a file open on this drive ({} waiting to upload, {} uploading). Save and close files on it, then choose Disconnect anyway.",
            snapshot.cache.queued, snapshot.cache.uploading
        ));
    }
    if snapshot.cache.errored != 0 || snapshot.cache.out_of_space {
        return Err(format!(
            "Cloud cache cannot be confirmed clean ({} errored files, out of space: {}). The process and cached data were retained.",
            snapshot.cache.errored, snapshot.cache.out_of_space
        ));
    }
    if snapshot.cache.queued != 0 || snapshot.cache.uploading != 0 {
        return Ok(Stop::Pending {
            queued: snapshot.cache.queued,
            uploading: snapshot.cache.uploading,
        });
    }
    api.quit()?;
    Ok(Stop::Requested)
}

pub(super) struct Client {
    password: String,
    authorization: String,
    filesystem: String,
    port: Option<u16>,
    quit_started: bool,
}

impl Client {
    pub fn new(filesystem: String) -> Result<Self, String> {
        let bytes = lucis_rover_platform::random::bytes::<32>().map_err(|error| {
            format!("Couldn't create private cloud control credentials: {error}")
        })?;
        let password = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self::with_password(filesystem, password))
    }

    fn with_password(filesystem: String, password: String) -> Self {
        Self {
            authorization: STANDARD.encode(format!("{USER}:{password}")),
            password,
            filesystem,
            port: None,
            quit_started: false,
        }
    }

    /// Control of a drive started by an earlier run, from its saved endpoint and password.
    pub fn resume(filesystem: String, password: String, port: u16) -> Self {
        Self {
            port: Some(port),
            ..Self::with_password(filesystem, password)
        }
    }

    pub fn password(&self) -> &str {
        &self.password
    }

    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn configure(&self, command: &mut Command) {
        command
            .args(["--rc", "--rc-addr", "127.0.0.1:0", "--rc-user", USER])
            .env("RCLONE_RC_PASS", &self.password);
    }

    pub fn observe(&mut self, stderr: &[u8]) -> Result<(), String> {
        if self.port.is_none() {
            self.port = endpoint(stderr)?;
        }
        Ok(())
    }

    pub fn remote(&mut self, process: u32) -> Remote<'_> {
        Remote {
            client: self,
            process,
        }
    }

    fn call(
        &mut self,
        process: u32,
        path: &'static str,
        body: &[u8],
    ) -> Result<Vec<u8>, RequestError> {
        let port = match self.port {
            Some(port) => port,
            None => tcp::loopback_listener(process)
                .map_err(|error| {
                    RequestError::before(format!("Couldn't locate private cloud control: {error}"))
                })?
                .ok_or_else(|| {
                    RequestError::before("The owned cloud control endpoint is not ready.")
                })?,
        };
        self.port = Some(port);
        request(port, process, &self.authorization, path, body)
    }

    fn acknowledge_quit(&mut self, reply: Result<Vec<u8>, RequestError>) -> Result<(), String> {
        match reply {
            Ok(bytes) => {
                self.quit_started = true;
                let value: serde_json::Value = decode(&bytes)?;
                if !value.as_object().is_some_and(serde_json::Map::is_empty) {
                    return Err("The cloud graceful-stop acknowledgment was not an empty object; completion is unconfirmed.".into());
                }
                Ok(())
            }
            Err(error) => {
                self.quit_started |= error.sent;
                Err(format!(
                    "Cloud graceful-stop acknowledgment is unconfirmed: {}. The process/cache were retained; a possibly sent request will not be replayed.",
                    error.message
                ))
            }
        }
    }
}

pub(super) struct Remote<'a> {
    client: &'a mut Client,
    process: u32,
}

impl Remote<'_> {
    fn verify(&mut self) -> Result<(), String> {
        #[derive(Deserialize)]
        struct Pid {
            pid: u32,
        }
        let bytes = self
            .client
            .call(self.process, "core/pid", b"{}")
            .map_err(|error| error.message)?;
        let pid: Pid = decode(&bytes)?;
        if pid.pid != self.process {
            return Err(
                "The authenticated cloud control reply has a different process identity.".into(),
            );
        }
        Ok(())
    }
}

impl Api for Remote<'_> {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        self.verify()?;
        let body = serde_json::to_vec(&serde_json::json!({ "fs": self.client.filesystem }))
            .map_err(|error| format!("Couldn't encode a cloud state request: {error}"))?;
        let bytes = self
            .client
            .call(self.process, "vfs/stats", &body)
            .map_err(|error| error.message)?;
        decode(&bytes)
    }

    fn quit(&mut self) -> Result<(), String> {
        let reply = self.client.call(self.process, "core/quit", b"{}");
        self.client.acknowledge_quit(reply)
    }

    fn quit_started(&self) -> bool {
        self.client.quit_started
    }
}

fn endpoint(stderr: &[u8]) -> Result<Option<u16>, String> {
    let text = String::from_utf8_lossy(stderr);
    let mut port = None;
    for line in text.split_inclusive('\n') {
        if !line.ends_with('\n') {
            continue;
        }
        let Some((_, url)) = line.split_once("Serving remote control on ") else {
            continue;
        };
        let value = url
            .trim()
            .strip_prefix("http://127.0.0.1:")
            .and_then(|value| value.strip_suffix('/'))
            .filter(|value| !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
            .and_then(|value| value.parse::<u16>().ok())
            .filter(|port| *port != 0)
            .ok_or("The cloud control endpoint is not a supported private loopback address.")?;
        if port.is_some_and(|port| port != value) {
            return Err("The cloud process reported multiple private control endpoints.".into());
        }
        port = Some(value);
    }
    Ok(port)
}

struct RequestError {
    sent: bool,
    message: String,
}

impl RequestError {
    fn before(message: impl Into<String>) -> Self {
        Self {
            sent: false,
            message: message.into(),
        }
    }

    fn after(message: impl Into<String>) -> Self {
        Self {
            sent: true,
            message: message.into(),
        }
    }
}

fn remaining(started: Instant) -> io::Result<Duration> {
    TIMEOUT
        .checked_sub(started.elapsed())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "The private control request took too long.",
            )
        })
}

fn write(stream: &mut TcpStream, mut bytes: &[u8], started: Instant) -> io::Result<()> {
    while !bytes.is_empty() {
        stream.set_write_timeout(Some(remaining(started)?))?;
        match stream.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

fn request(
    port: u16,
    process: u32,
    authorization: &str,
    path: &'static str,
    body: &[u8],
) -> Result<Vec<u8>, RequestError> {
    if body.len() > MAX_BODY {
        return Err(RequestError::before(
            "The cloud control request exceeds its supported bound.",
        ));
    }
    let started = Instant::now();
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT).map_err(|error| {
        RequestError::before(format!(
            "Couldn't connect to private cloud control: {error}"
        ))
    })?;
    tcp::verify_loopback_peer(&stream, process).map_err(|error| {
        RequestError::before(format!(
            "Private cloud control identity is unconfirmed: {error}"
        ))
    })?;
    remaining(started).map_err(|error| RequestError::before(error.to_string()))?;
    let header = format!(
        "POST /{path} HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Basic {authorization}\r\nContent-Type: application/json\r\nAccept: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    write(&mut stream, header.as_bytes(), started)
        .and_then(|()| write(&mut stream, body, started))
        .map_err(|error| {
            RequestError::after(format!(
                "Couldn't finish writing private cloud control: {error}"
            ))
        })?;
    let mut response = Vec::new();
    let mut buffer = [0; 4096];
    loop {
        stream
            .set_read_timeout(Some(
                remaining(started).map_err(|error| RequestError::after(error.to_string()))?,
            ))
            .map_err(|error| {
                RequestError::after(format!("Couldn't bound private control reads: {error}"))
            })?;
        let read = match stream.read(&mut buffer) {
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                return Err(RequestError::after(format!(
                    "Couldn't finish reading private cloud control: {error}"
                )));
            }
        };
        if read == 0 {
            break;
        }
        if response.len().saturating_add(read) > MAX_HEADERS + MAX_BODY {
            return Err(RequestError::after(
                "The private cloud control reply exceeds its supported bound.",
            ));
        }
        response.extend_from_slice(&buffer[..read]);
    }
    response_body(&response)
        .map(ToOwned::to_owned)
        .map_err(RequestError::after)
}

fn response_body(response: &[u8]) -> Result<&[u8], String> {
    let at = response
        .windows(4)
        .position(|bytes| bytes == b"\r\n\r\n")
        .filter(|at| *at + 4 <= MAX_HEADERS)
        .ok_or("The private cloud control reply has missing or oversized headers.")?;
    let headers = std::str::from_utf8(&response[..at])
        .map_err(|_| "The private cloud control headers are not valid text.")?;
    if !headers.is_ascii()
        || headers
            .bytes()
            .any(|byte| byte.is_ascii_control() && !b"\r\n\t".contains(&byte))
    {
        return Err("The private cloud control headers contain unsupported characters.".into());
    }
    let mut lines = headers.split("\r\n");
    let mut status = lines
        .next()
        .ok_or("The private cloud control status is missing.")?
        .split_whitespace();
    if !matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err("The private cloud control response uses an unsupported protocol.".into());
    }
    let code = status
        .next()
        .ok_or("The private cloud control status code is missing.")?;
    if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err("The private cloud control status code is malformed.".into());
    }
    if code != "200" {
        return Err(format!(
            "Private cloud control returned HTTP {code}; no successful state/stop acknowledgment was accepted."
        ));
    }
    let mut length = None;
    let mut json = None;
    for line in lines {
        let (name, value) = line
            .split_once(':')
            .ok_or("The private cloud control headers are malformed.")?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
        {
            return Err("The private cloud control header name is malformed.".into());
        }
        let value = value.trim();
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(
                "The private cloud control reply uses unsupported transfer encoding.".into(),
            );
        }
        if name.eq_ignore_ascii_case("content-length") {
            if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err("The private cloud control length is malformed.".into());
            }
            let parsed = value
                .parse::<usize>()
                .ok()
                .filter(|length| *length <= MAX_BODY)
                .ok_or("The private cloud control length is invalid or oversized.")?;
            if length.replace(parsed).is_some() {
                return Err("The private cloud control reply has duplicate lengths.".into());
            }
        }
        if name.eq_ignore_ascii_case("content-type") {
            let parsed = value
                .split(';')
                .next()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case("application/json"));
            if json.replace(parsed).is_some() {
                return Err("The private cloud control reply has duplicate content types.".into());
            }
        }
    }
    let body = &response[at + 4..];
    if json != Some(true)
        || body.len() > MAX_BODY
        || length.is_some_and(|length| length != body.len())
    {
        return Err("The private cloud control reply is not complete bounded JSON.".into());
    }
    Ok(body)
}

fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    if bytes
        .iter()
        .copied()
        .find(|byte| !byte.is_ascii_whitespace())
        != Some(b'{')
    {
        return Err("The private cloud control reply is not a JSON object.".into());
    }
    serde_json::from_slice(bytes).map_err(|error| {
        format!("The private cloud control JSON is invalid at line {}, column {}; no state/stop acknowledgment was accepted.", error.line(), error.column())
    })
}

#[cfg(test)]
mod tests;
