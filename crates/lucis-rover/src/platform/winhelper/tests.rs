use super::*;
use std::{
    fs::OpenOptions,
    os::windows::{fs::OpenOptionsExt, process::CommandExt},
    process::{Command, Stdio},
};

const PIPE: &str = "LUCIS_ROVER_OWNED_HELPER_PROBE_PIPE";
const ROLE: &str = "LUCIS_ROVER_OWNED_HELPER_PROBE_ROLE";
const ENTRY: &str = "platform::winhelper::tests::owned_helper_entry";

#[test]
fn owned_helper_entry() {
    let Some(name) = std::env::var_os(PIPE) else {
        return;
    };
    let role = std::env::var(ROLE).unwrap();
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(name)
        .unwrap();
    let mut request = vec![];
    BufReader::new(&mut file)
        .read_until(b'\n', &mut request)
        .unwrap();
    assert_eq!(request, b"owned request\n");
    match role.as_str() {
        "truncated" => file
            .write_all(br#"{"ok":true,"message":"not confirmed"}"#)
            .unwrap(),
        "excess" => {
            if let Err(error) = file.write_all(&vec![b'x'; MAX_RESPONSE_BYTES + 2]) {
                assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
            }
        }
        "stalled" => {
            let mut rest = vec![];
            file.read_to_end(&mut rest).unwrap();
            assert!(rest.is_empty());
        }
        _ => {
            file.write_all(b"{\"ok\":true,\"message\":\"confirmed\"}\n")
                .unwrap();
            let mut rest = vec![];
            file.read_to_end(&mut rest).unwrap();
            assert!(
                rest.is_empty(),
                "Session did not close its pipe before waiting for exit"
            );
            if role == "late-exit" {
                std::process::exit(7);
            }
        }
    }
}

fn child(role: &str) -> Session {
    Session::create(|name| {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", ENTRY, "--nocapture"])
            .env(PIPE, name)
            .env(ROLE, role)
            .creation_flags(lucis_rover_platform::process::CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .map(OwnedProcess::from_child)
            .map_err(|error| error.to_string())
    })
    .unwrap()
}

fn read(session: Session, timeout: Duration) -> Completion<String> {
    exchange(session, deadline(Duration::from_secs(5), None), |pipe| {
        pipe.stream(deadline(Duration::from_secs(5), None))
            .write_all(b"owned request\n")
            .map_err(|error| error.to_string())?;
        response_frame(pipe.stream(deadline(timeout, None))).map(|response| response.message)
    })
}

#[test]
fn confirmed_replies_survive_distinct_helper_exit_errors_and_wait_for_actual_exit() {
    for role in ["success", "late-exit"] {
        let completion = read(child(role), Duration::from_secs(5));
        assert_eq!(completion.result.as_deref(), Ok("confirmed"));
        assert_eq!(completion.exit_error.is_some(), role == "late-exit");
        if let Some(error) = &completion.exit_error {
            assert!(error.contains("code 7"));
        }
        let message = completion.into_result().unwrap();
        assert!(message.starts_with("confirmed"));
        assert_eq!(message.contains("Warning:"), role == "late-exit");
    }
}

#[test]
fn incomplete_excess_and_stalled_responses_fail_without_losing_helper_ownership() {
    for (role, expected) in [
        ("truncated", "complete response"),
        ("excess", "byte limit"),
        ("stalled", "deadline"),
    ] {
        let timeout = if role == "stalled" {
            Duration::from_millis(100)
        } else {
            Duration::from_secs(5)
        };
        let completion = read(child(role), timeout);
        assert!(completion.result.unwrap_err().contains(expected), "{role}");
        assert!(
            completion.exit_error.is_none(),
            "{role}: {:?}",
            completion.exit_error
        );
    }
}

#[test]
fn unexpected_pipe_client_cannot_receive_a_request() {
    let mut client = None;
    let session = Session::create(|name| {
        client = Some(
            OpenOptions::new()
                .read(true)
                .write(true)
                .share_mode(0)
                .open(name)
                .unwrap(),
        );
        Command::new("cmd.exe")
            .args(["/d", "/c", "exit", "0"])
            .creation_flags(lucis_rover_platform::process::CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(OwnedProcess::from_child)
            .map_err(|error| error.to_string())
    })
    .unwrap();
    let completion = exchange(
        session,
        deadline(Duration::from_secs(5), None),
        |_| -> Result<(), String> {
            panic!("An unexpected client was allowed to exchange a request")
        },
    );
    assert!(
        completion
            .result
            .unwrap_err()
            .contains("unexpected process")
    );
    assert!(completion.exit_error.is_none());
    let mut bytes = vec![];
    client.unwrap().read_to_end(&mut bytes).unwrap();
    assert!(bytes.is_empty());
}

#[test]
fn oversized_requests_and_unframed_json_are_rejected_before_dispatch() {
    let error = request_frame(&HelperRequest {
        version: 4,
        action: HelperAction::RemoveMountPoint {
            mount_point: "x".repeat(MAX_REQUEST_BYTES),
        },
    })
    .unwrap_err();
    assert!(error.contains("nothing was sent"));
    assert!(response_frame(&br#"{"ok":true,"message":"not confirmed"}"#[..]).is_err());
    assert!(response_frame(&b"not json\n"[..]).is_err());
}
