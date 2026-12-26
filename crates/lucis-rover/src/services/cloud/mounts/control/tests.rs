use super::*;
use std::{net::TcpListener, thread};

const SNAPSHOT: &[u8] = br#"{"diskCache":{"uploadsQueued":0,"uploadsInProgress":0,"erroredFiles":0,"outOfSpace":false},"opt":{"ReadOnly":true}}"#;

struct Fake {
    snapshot: Snapshot,
    quit_calls: usize,
    quit_error: bool,
}

impl Api for Fake {
    fn snapshot(&mut self) -> Result<Snapshot, String> {
        decode(
            &serde_json::to_vec(&serde_json::json!({
                "diskCache": {
                    "uploadsQueued": self.snapshot.cache.queued,
                    "uploadsInProgress": self.snapshot.cache.uploading,
                    "erroredFiles": self.snapshot.cache.errored,
                    "outOfSpace": self.snapshot.cache.out_of_space
                },
                "opt": { "ReadOnly": self.snapshot.opt.read_only }
            }))
            .unwrap(),
        )
    }

    fn quit(&mut self) -> Result<(), String> {
        self.quit_calls += 1;
        if self.quit_error {
            Err("Owned stop acknowledgment was lost.".into())
        } else {
            Ok(())
        }
    }

    fn quit_started(&self) -> bool {
        self.quit_calls != 0
    }
}

fn fake() -> Fake {
    Fake {
        snapshot: decode(SNAPSHOT).unwrap(),
        quit_calls: 0,
        quit_error: false,
    }
}

#[test]
fn zero_upload_counters_do_not_prove_writable_handles_are_quiescent() {
    let mut api = fake();
    api.snapshot.opt.read_only = false;
    let error = match stop(&mut api, false, false) {
        Err(error) => error,
        Ok(_) => panic!("Writable zero counters were promoted to safe shutdown"),
    };
    assert!(error.contains("open-writer barrier"));
    assert!(error.contains("no forced disconnect"));
    assert_eq!(api.quit_calls, 0);
    api.snapshot.opt.read_only = true;
    assert!(stop(&mut api, false, false).is_err());
    assert_eq!(api.quit_calls, 0);
}

#[test]
fn disconnect_anyway_still_drains_uploads_and_keeps_a_cache_with_errors() {
    let mut api = fake();
    api.snapshot.opt.read_only = false;
    api.snapshot.cache.errored = 1;
    assert!(matches!(stop(&mut api, false, true), Err(error) if error.contains("errored")));
    api.snapshot.cache.errored = 0;
    api.snapshot.cache.queued = 2;
    assert!(matches!(
        stop(&mut api, false, true).unwrap(),
        Stop::Pending { queued: 2, .. }
    ));
    assert_eq!(api.quit_calls, 0);
    api.snapshot.cache.queued = 0;
    assert!(matches!(
        stop(&mut api, false, true).unwrap(),
        Stop::Requested
    ));
    assert_eq!(api.quit_calls, 1);
}

#[test]
fn read_only_cache_must_drain_without_errors_before_one_graceful_request() {
    let mut api = fake();
    api.snapshot.opt.read_only = false;
    assert!(stop(&mut api, true, false).is_err());
    assert_eq!(api.quit_calls, 0);
    api.snapshot.opt.read_only = true;
    api.snapshot.cache.queued = 2;
    api.snapshot.cache.uploading = 1;
    assert!(matches!(
        stop(&mut api, true, false).unwrap(),
        Stop::Pending {
            queued: 2,
            uploading: 1
        }
    ));
    assert_eq!(api.quit_calls, 0);
    api.snapshot.cache.queued = 0;
    api.snapshot.cache.uploading = 0;
    api.snapshot.cache.errored = 1;
    assert!(stop(&mut api, true, false).is_err());
    api.snapshot.cache.errored = 0;
    api.snapshot.cache.out_of_space = true;
    assert!(stop(&mut api, true, false).is_err());
    api.snapshot.cache.out_of_space = false;
    assert!(matches!(
        stop(&mut api, true, false).unwrap(),
        Stop::Requested
    ));
    assert!(matches!(
        stop(&mut api, true, false).unwrap(),
        Stop::Requested
    ));
    assert_eq!(api.quit_calls, 1);
}

#[test]
fn missing_invalid_or_duplicate_safety_fields_do_not_become_empty_success() {
    for bytes in [
        b"{}".as_slice(),
        b"[]",
        br#"{"diskCache":{"uploadsQueued":-1,"uploadsInProgress":0,"erroredFiles":0,"outOfSpace":false},"opt":{"ReadOnly":true}}"#,
        br#"{"diskCache":{"uploadsQueued":0,"uploadsInProgress":0,"erroredFiles":0,"outOfSpace":false},"opt":{"ReadOnly":true,"ReadOnly":false}}"#,
        br#"{"diskCache":{"uploadsQueued":0,"uploadsInProgress":0,"erroredFiles":0,"outOfSpace":false},"opt":{"ReadOnly":"true"}}"#
    ] {
        assert!(decode::<Snapshot>(bytes).is_err());
    }
    assert!(
        response_body(
            b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: 3\r\n\r\n{}"
        )
        .is_err()
    );
    assert!(
        response_body(b"HTTP/1.0 302 Redirect\r\nContent-Type: application/json\r\n\r\n{}")
            .is_err()
    );
    assert!(response_body(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}").is_err());
}

#[test]
fn startup_endpoints_and_command_credentials_stay_private_and_bounded() {
    assert_eq!(
        endpoint(b"NOTICE: Serving remote control on http://127.0.0.1:5572/\n").unwrap(),
        Some(5572)
    );
    for value in [
        b"Serving remote control on http://example.com:5572/\n".as_slice(),
        b"Serving remote control on http://127.0.0.1:0/\n",
        b"Serving remote control on http://127.0.0.1:65536/\n",
        b"Serving remote control on http://127.0.0.1:10/\nServing remote control on http://127.0.0.1:11/\n",
    ] {
        assert!(endpoint(value).is_err());
    }
    assert_eq!(
        endpoint(b"Serving remote control on http://127.0.0.1:55").unwrap(),
        None
    );
    let client = Client::with_password("owned:".into(), "owned-control-only".into());
    let mut command = Command::new("owned-rclone.exe");
    client.configure(&mut command);
    assert!(command.get_args().all(|arg| arg != "owned-control-only"));
    assert!(command.get_envs().any(|(name, value)| {
        name == "RCLONE_RC_PASS" && value.is_some_and(|value| value == "owned-control-only")
    }));
}

#[test]
fn uncertain_quit_acknowledgments_cannot_replay_a_possibly_sent_stop() {
    let mut api = fake();
    api.quit_error = true;
    assert!(stop(&mut api, true, false).is_err());
    assert!(matches!(
        stop(&mut api, true, false).unwrap(),
        Stop::Requested
    ));
    assert_eq!(api.quit_calls, 1);

    let mut client = Client::with_password("owned:".into(), "owned-control-only".into());
    assert!(
        client
            .acknowledge_quit(Err(RequestError::before("not connected")))
            .is_err()
    );
    assert!(!client.quit_started);
    assert!(
        client
            .acknowledge_quit(Err(RequestError::after("reply lost")))
            .is_err()
    );
    assert!(client.quit_started);
    let mut client = Client::with_password("owned:".into(), "owned-control-only".into());
    assert!(client.acknowledge_quit(Ok(b"{".to_vec())).is_err());
    assert!(client.quit_started);
}

#[test]
fn malformed_http_headers_and_oversized_replies_cannot_acknowledge_a_stop() {
    for response in [
        b"HTTP/1.0 200 OK\r\nContent-Type: text/plain\r\nContent-Type: application/json\r\n\r\n{}".as_slice(),
        b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nTransfer-Encoding: chunked\r\n\r\n{}",
        b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: +2\r\n\r\n{}",
        b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nbad name: ignored\r\n\r\n{}",
    ] {
        assert!(response_body(response).is_err());
    }
    let error = response_body(b"HTTP/1.0 owned-private-value OK\r\n\r\n{}").unwrap_err();
    assert!(!error.contains("owned-private-value"));
    let mut response = b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n".to_vec();
    response.extend(std::iter::repeat_n(b' ', MAX_BODY + 1));
    assert!(response_body(&response).is_err());
    let mut headers = b"HTTP/1.0 200 OK\r\nX-Owned: ".to_vec();
    headers.extend(std::iter::repeat_n(b'x', MAX_HEADERS));
    headers.extend_from_slice(b"\r\nContent-Type: application/json\r\n\r\n{}");
    assert!(response_body(&headers).is_err());
}

fn server(body: &'static [u8]) -> (u16, thread::JoinHandle<Vec<u8>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let handle = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    assert!(
                        Instant::now() < deadline,
                        "Owned control socket was not connected"
                    );
                    thread::sleep(Duration::from_millis(1));
                }
                Err(error) => panic!("Owned control accept failed: {error}"),
            }
        };
        stream.set_nonblocking(false).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut wire = Vec::new();
        let mut buffer = [0; 1024];
        loop {
            let read = stream.read(&mut buffer).unwrap();
            if read == 0 {
                break;
            }
            wire.extend_from_slice(&buffer[..read]);
            assert!(wire.len() <= 4096);
            if wire
                .windows(4)
                .position(|bytes| bytes == b"\r\n\r\n")
                .is_some_and(|at| wire.len() >= at + 6)
            {
                let response = format!(
                    "HTTP/1.0 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(response.as_bytes()).unwrap();
                stream.write_all(body).unwrap();
                break;
            }
        }
        wire
    });
    (port, handle)
}

#[test]
fn owned_http_peer_receives_authenticated_requests_and_strict_bounded_json() {
    let (port, handle) = server(SNAPSHOT);
    let result = request(
        port,
        std::process::id(),
        "owned-authorization",
        "vfs/stats",
        b"{}",
    );
    let bytes = match result {
        Ok(bytes) => bytes,
        Err(error) => panic!("{}", error.message),
    };
    let snapshot: Snapshot = decode(&bytes).unwrap();
    assert!(snapshot.opt.read_only);
    let wire = String::from_utf8(handle.join().unwrap()).unwrap();
    assert!(wire.starts_with("POST /vfs/stats HTTP/1.0"));
    assert!(wire.contains("Authorization: Basic owned-authorization\r\n"));
}

#[test]
fn mismatched_connected_process_receives_no_credentials_or_request_bytes() {
    let (port, handle) = server(SNAPSHOT);
    let error = match request(port, u32::MAX, "must-not-send", "core/quit", b"{}") {
        Err(error) => error,
        Ok(_) => panic!("A different process was accepted as owned control"),
    };
    assert!(!error.sent);
    assert!(error.message.contains("identity is unconfirmed"));
    assert!(handle.join().unwrap().is_empty());
}
