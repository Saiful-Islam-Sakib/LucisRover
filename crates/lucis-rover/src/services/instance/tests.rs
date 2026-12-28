use super::*;
use std::sync::{Arc, atomic::Ordering, mpsc};

fn unique_name() -> OsString {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!(r"\\.\pipe\LucisRover-test-{}-{nanos}", std::process::id()).into()
}

#[test]
fn paths_survive_the_trip_even_when_they_are_not_valid_unicode() {
    let odd = PathBuf::from(OsString::from_wide(&[
        u16::from(b'C'),
        u16::from(b':'),
        u16::from(b'\\'),
        0xD800,
    ]));
    for open in [None, Some(PathBuf::from(r"C:\Users\a b\é")), Some(odd)] {
        let bytes = encode(open.as_deref());
        assert_eq!(decode(&bytes[4..]), open);
    }
}

#[test]
fn later_launches_reach_the_first_window_and_a_bad_one_does_not_stop_it() {
    let name = unique_name();
    assert_eq!(hand_over(&name, None).unwrap(), HandOver::NoWindow);
    let server = claim(&name).expect("first claim");
    assert!(claim(&name).is_none(), "a second copy can't claim the name");
    let cancel = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let separate = Arc::new(AtomicBool::new(false));
    let listener = {
        let cancel = cancel.clone();
        let separate = separate.clone();
        std::thread::spawn(move || {
            listen(server, &cancel, &separate, |open| tx.send(open).unwrap())
        })
    };

    // A client claiming an over-long path is dropped without an answer.
    let mut bad = pipe::open_existing(&name, Duration::from_secs(3))
        .unwrap()
        .unwrap();
    bad.write_all(&(MAX_UNITS + 1).to_le_bytes()).unwrap();
    assert!(bad.read_exact(&mut [0u8; 1]).is_err());
    drop(bad);

    let folder = PathBuf::from(r"D:\Projects");
    assert_eq!(
        hand_over(&name, Some(&folder)).unwrap(),
        HandOver::Delivered
    );
    assert_eq!(hand_over(&name, None).unwrap(), HandOver::Delivered);
    assert_eq!(rx.recv().unwrap(), Some(folder.clone()));
    assert_eq!(rx.recv().unwrap(), None);

    // A launch slow to read the answer still gets it: the window waits for it to hang up.
    let mut slow = pipe::open_existing(&name, Duration::from_secs(3))
        .unwrap()
        .unwrap();
    slow.write_all(&encode(None)).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    let mut ack = [0u8; 1];
    slow.read_exact(&mut ack).unwrap();
    drop(slow);
    assert_eq!(rx.recv().unwrap(), None);

    // With the window's setting at "New window", the launch is told to open its own.
    separate.store(true, Ordering::Relaxed);
    assert_eq!(
        hand_over(&name, Some(&folder)).unwrap(),
        HandOver::OpenSeparately
    );
    separate.store(false, Ordering::Relaxed);
    assert_eq!(hand_over(&name, None).unwrap(), HandOver::Delivered);
    assert_eq!(
        rx.recv().unwrap(),
        None,
        "the declined launch was not delivered"
    );

    cancel.store(true, Ordering::Relaxed);
    listener.join().unwrap().unwrap();
    assert_eq!(hand_over(&name, None).unwrap(), HandOver::NoWindow);
}
