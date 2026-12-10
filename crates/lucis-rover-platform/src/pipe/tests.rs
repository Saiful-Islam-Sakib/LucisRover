use super::*;
use std::{
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

fn name() -> std::ffi::OsString {
    format!(
        r"\\.\pipe\lucis-owned-pipe-test-{:032x}",
        windows::core::GUID::new().unwrap().to_u128()
    )
    .into()
}

fn client(name: &OsStr) -> File {
    connect_client(name).unwrap()
}

fn bounded<'a>(cancel: Option<&'a AtomicBool>) -> Control<'a> {
    Control {
        deadline: Some(Instant::now() + Duration::from_secs(3)),
        cancel,
    }
}

#[test]
fn client_rejects_embedded_nul_instead_of_opening_its_prefix() {
    let name = name();
    let _server = Server::create(&name).unwrap();
    let mut alias = name;
    alias.push("\0another-pipe");
    assert!(connect_client(&alias).is_err());
}

#[test]
fn accepts_early_and_pending_clients_and_exchanges_bytes() {
    for early in [true, false] {
        thread::scope(|scope| {
            let name = name();
            let mut server = Server::create(&name).unwrap();
            let (ready, opened) = mpsc::channel();
            scope.spawn(move || {
                if !early {
                    thread::sleep(Duration::from_millis(40));
                }
                let mut file = client(&name);
                ready.send(()).unwrap();
                file.write_all(b"first").unwrap();
                let mut response = [0; 6];
                file.read_exact(&mut response).unwrap();
                assert_eq!(&response, b"second");
            });
            if early {
                opened.recv_timeout(Duration::from_secs(3)).unwrap();
            }
            server.connect(bounded(None)).unwrap();
            assert_eq!(server.client_process_id().unwrap(), std::process::id());
            let mut stream = server.stream(bounded(None));
            let mut request = [0; 5];
            stream.read_exact(&mut request).unwrap();
            assert_eq!(&request, b"first");
            stream.write_all(b"second").unwrap();
        });
    }
}

#[test]
fn accept_timeout_and_precancel_leave_no_connection_worker() {
    let mut server = Server::create(&name()).unwrap();
    let started = Instant::now();
    let error = server
        .connect(Control {
            deadline: Some(Instant::now() + Duration::from_millis(30)),
            cancel: None,
        })
        .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(started.elapsed() < Duration::from_secs(2));
    let cancelled = AtomicBool::new(true);
    assert_eq!(
        server
            .connect(bounded(Some(&cancelled)))
            .unwrap_err()
            .kind(),
        io::ErrorKind::ConnectionAborted
    );
}

#[test]
fn timed_out_read_is_drained_before_the_next_read_uses_its_buffer() {
    thread::scope(|scope| {
        let name = name();
        let mut server = Server::create(&name).unwrap();
        let (send, receive) = mpsc::channel();
        scope.spawn(move || {
            let mut file = client(&name);
            receive.recv_timeout(Duration::from_secs(3)).unwrap();
            file.write_all(b"fresh").unwrap();
        });
        server.connect(bounded(None)).unwrap();
        let mut old = [0; 5];
        let error = server
            .stream(Control {
                deadline: Some(Instant::now() + Duration::from_millis(30)),
                cancel: None,
            })
            .read(&mut old)
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        send.send(()).unwrap();
        let mut fresh = [0; 5];
        server.stream(bounded(None)).read_exact(&mut fresh).unwrap();
        assert_eq!(&fresh, b"fresh");
        assert_eq!(old, [0; 5]);
    });
}

#[test]
fn cancellation_drains_pending_reads_and_backpressured_writes() {
    for writing in [false, true] {
        thread::scope(|scope| {
            let name = name();
            let mut server = Server::create(&name).unwrap();
            let (send, receive) = mpsc::channel();
            scope.spawn(move || {
                let _file = client(&name);
                receive.recv_timeout(Duration::from_secs(3)).unwrap();
            });
            server.connect(bounded(None)).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let signal = stop.clone();
            scope.spawn(move || {
                thread::sleep(Duration::from_millis(40));
                signal.store(true, Ordering::Relaxed);
            });
            let mut stream = server.stream(bounded(Some(&stop)));
            let error = if writing {
                stream.write_all(&vec![1; 128 * 1024])
            } else {
                stream.read_exact(&mut [0; 1])
            }
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::ConnectionAborted);
            send.send(()).unwrap();
        });
    }
}

#[test]
fn disconnected_client_is_eof_not_an_empty_successful_frame() {
    let name = name();
    let mut server = Server::create(&name).unwrap();
    let file = client(&name);
    server.connect(bounded(None)).unwrap();
    drop(file);
    assert_eq!(server.stream(bounded(None)).read(&mut [0; 1]).unwrap(), 0);
}
