use super::*;
use crate::cloud::Kind;
use std::{
    collections::BTreeMap,
    sync::{Barrier, atomic::Ordering, mpsc},
    thread,
    time::{Duration, Instant},
};

const TIMEOUT: Duration = Duration::from_secs(10);

fn tools(name: &str) -> Tools {
    Tools {
        rclone: Some(name.into()),
        winfsp: true,
        checked: true,
    }
}

fn conn(automount: bool) -> Conn {
    Conn {
        id: format!("owned-{automount}"),
        name: "Owned discovery fixture".into(),
        kind: Kind::Sftp,
        values: BTreeMap::new(),
        root: String::new(),
        letter: None,
        folder: None,
        automount,
        read_only: false,
    }
}

fn owner() -> Discovery {
    Discovery::new(&Wake::new(|_| {}))
}

fn finish(owner: &mut Discovery) -> Update {
    let deadline = Instant::now() + TIMEOUT;
    let mut result = Update::default();
    loop {
        let update = owner.poll();
        result.notices.extend(update.notices);
        if update.startup.is_some() {
            assert!(result.startup.is_none());
            result.startup = update.startup;
        }
        if !owner.is_busy() {
            return result;
        }
        assert!(Instant::now() < deadline, "Cloud discovery did not exit");
        thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn replacements_wait_for_actual_exit_and_only_the_latest_snapshot_applies() {
    let mut owner = owner();
    owner.tools = tools("cached");
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    owner
        .request_using(true, move |cancel| {
            ready.send(()).unwrap();
            released.recv_timeout(TIMEOUT).unwrap();
            assert!(cancel.is_cancelled());
            Some(tools("obsolete"))
        })
        .unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    owner
        .request_using(true, |_| panic!("An obsolete pending discovery ran"))
        .unwrap();
    let ran = Arc::new(AtomicBool::new(false));
    let worker_ran = ran.clone();
    owner
        .request_using(true, move |_| {
            worker_ran.store(true, Ordering::Release);
            Some(tools("current"))
        })
        .unwrap();
    assert!(owner.poll().notices.is_empty());
    assert!(!ran.load(Ordering::Acquire));
    assert_eq!(owner.tools(), &tools("cached"));
    release.send(()).unwrap();
    assert!(finish(&mut owner).notices.is_empty());
    assert!(ran.load(Ordering::Acquire));
    assert_eq!(owner.tools(), &tools("current"));
}

struct Release(Arc<Barrier>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.wait();
    }
}

#[test]
fn startup_waits_for_actual_exit_and_late_failure_keeps_facts_without_connecting() {
    let barrier = Arc::new(Barrier::new(2));
    let held = barrier.clone();
    let (ready, waiting) = mpsc::channel();
    let wake = Wake::new(move |_| {
        if thread::current()
            .name()
            .is_some_and(|name| name.starts_with("lucis-cloud-tool-discovery-"))
        {
            ready.send(()).unwrap();
            held.wait();
            panic!("injected late discovery wake failure");
        }
    });
    let mut owner = Discovery::new(&wake);
    owner.startup = Some((vec![conn(true)], Arc::new(AtomicBool::new(false))));
    owner
        .request_using(true, |_| Some(tools("confirmed")))
        .unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    let release = Release(barrier);
    let update = owner.poll();
    assert!(owner.is_busy());
    assert!(update.startup.is_none());
    assert!(!owner.tools().checked);
    drop(release);
    let update = finish(&mut owner);
    assert!(update.startup.is_none());
    assert_eq!(owner.tools(), &tools("confirmed"));
    assert!(
        update.notices[0].contains("injected late discovery wake failure"),
        "{:?}",
        update.notices
    );
    assert!(owner.error().is_some());
}

#[test]
fn failed_discovery_retains_the_snapshot_and_explicit_recheck_recovers() {
    let mut owner = owner();
    owner.tools = tools("previous");
    owner
        .request_using(true, |_| panic!("owned discovery failure"))
        .unwrap();
    let update = finish(&mut owner);
    assert!(update.notices[0].contains("owned discovery failure"));
    assert!(owner.error().unwrap().contains("owned discovery failure"));
    assert_eq!(owner.tools(), &tools("previous"));
    owner
        .request_using(true, |_| Some(tools("rechecked")))
        .unwrap();
    assert!(finish(&mut owner).notices.is_empty());
    assert!(owner.error().is_none());
    assert_eq!(owner.tools(), &tools("rechecked"));
}

#[test]
fn startup_consumes_only_automount_connections_once_and_honors_external_pause() {
    for paused in [false, true] {
        let mut owner = owner();
        let cancel = Arc::new(AtomicBool::new(false));
        owner.startup = Some((vec![conn(true), conn(false)], cancel.clone()));
        owner
            .request_using(true, |_| Some(tools("available")))
            .unwrap();
        cancel.store(paused, Ordering::Release);
        let update = finish(&mut owner);
        if paused {
            assert!(update.startup.is_none());
        } else {
            let (conns, token) = update.startup.unwrap();
            assert_eq!(conns, [conn(true)]);
            assert!(Arc::ptr_eq(&cancel, &token));
        }
        owner
            .request_using(true, |_| Some(tools("available-again")))
            .unwrap();
        assert!(finish(&mut owner).startup.is_none());
    }
}

#[test]
fn close_keep_running_retains_old_read_ownership_without_reviving_old_startup() {
    let mut owner = owner();
    let cancel = Arc::new(AtomicBool::new(false));
    owner.startup = Some((vec![conn(true)], cancel.clone()));
    let (ready, waiting) = mpsc::channel();
    let (release, released) = mpsc::channel();
    owner
        .request_using(true, move |_| {
            ready.send(()).unwrap();
            released.recv_timeout(TIMEOUT).unwrap();
            panic!("retired discovery failure")
        })
        .unwrap();
    waiting.recv_timeout(TIMEOUT).unwrap();
    owner.begin_shutdown();
    assert!(owner.is_busy());
    assert!(cancel.load(Ordering::Acquire));
    assert!(
        owner
            .request_using(true, |_| panic!("Closing accepted work"))
            .is_err()
    );
    owner.keep_running();
    owner.request_using(true, |_| Some(tools("fresh"))).unwrap();
    assert!(owner.poll().startup.is_none());
    assert!(!owner.tools().checked);
    release.send(()).unwrap();
    let update = finish(&mut owner);
    assert!(update.startup.is_none());
    assert!(
        update
            .notices
            .iter()
            .any(|notice| notice.contains("retired discovery failure"))
    );
    assert_eq!(owner.tools(), &tools("fresh"));
}
