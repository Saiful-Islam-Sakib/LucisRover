use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

struct FakeRegistry {
    names: Vec<Result<OsString, i32>>,
    enumeration_error: Option<usize>,
    close_error: bool,
    cancel_on_subkey: Option<CancelToken>,
    read: Arc<AtomicUsize>,
    closed: Arc<AtomicUsize>,
}

impl FakeRegistry {
    fn new(names: Vec<Result<OsString, i32>>) -> Self {
        Self {
            names,
            enumeration_error: None,
            close_error: false,
            cancel_on_subkey: None,
            read: Arc::default(),
            closed: Arc::default(),
        }
    }
}

impl Registry for FakeRegistry {
    fn subkey(&mut self, index: u32) -> io::Result<Option<OsString>> {
        if let Some(cancel) = &self.cancel_on_subkey {
            cancel.cancel();
        }
        if self.enumeration_error == Some(index as usize) {
            return Err(io::Error::from_raw_os_error(5));
        }
        Ok(((index as usize) < self.names.len()).then(|| index.to_string().into()))
    }

    fn name(&mut self, subkey: &OsStr) -> io::Result<OsString> {
        self.read.fetch_add(1, Ordering::SeqCst);
        let index = subkey.to_str().unwrap().parse::<usize>().unwrap();
        self.names[index]
            .clone()
            .map_err(io::Error::from_raw_os_error)
    }

    fn close(self) -> io::Result<()> {
        self.closed.fetch_add(1, Ordering::SeqCst);
        if self.close_error {
            Err(io::Error::from_raw_os_error(6))
        } else {
            Ok(())
        }
    }
}

#[test]
fn registry_partial_value_enumeration_and_close_failures_retain_known_distributions() {
    let mut registry = FakeRegistry::new(vec![
        Ok("Ubuntu".into()),
        Err(5),
        Ok("Debian".into()),
        Ok("unread".into()),
    ]);
    registry.enumeration_error = Some(3);
    registry.close_error = true;
    let closed = registry.closed.clone();
    let report = read_using(&CancelToken::default(), || Ok(registry));
    assert_eq!(
        report.items,
        [OsString::from("Ubuntu"), OsString::from("Debian")]
    );
    assert_eq!(report.errors.len(), 3);
    assert!(report.errors[0].contains("registration"));
    assert!(report.errors[1].contains("enumerate"));
    assert!(report.errors[2].contains("close"));
    assert_eq!(closed.load(Ordering::SeqCst), 1);
}

#[test]
fn absent_registration_key_is_not_an_access_denied_empty_success() {
    for code in [2, 3, 5] {
        let report = read_using::<FakeRegistry>(&CancelToken::default(), || {
            Err(io::Error::from_raw_os_error(code))
        });
        assert!(report.items.is_empty());
        assert_eq!(report.errors.is_empty(), code != 5);
        assert!(!report.cancelled);
    }
}

#[test]
fn registry_cancellation_closes_open_keys_and_skips_value_reads() {
    let cancel = CancelToken::default();
    let mut registry = FakeRegistry::new(vec![Ok("Ubuntu".into())]);
    registry.cancel_on_subkey = Some(cancel.clone());
    let read = registry.read.clone();
    let closed = registry.closed.clone();
    let report = read_using(&cancel, || Ok(registry));
    assert!(report.cancelled && report.items.is_empty());
    assert_eq!(read.load(Ordering::SeqCst), 0);
    assert_eq!(closed.load(Ordering::SeqCst), 1);

    let report = read_using::<FakeRegistry>(&cancel, || {
        panic!("cancelled registry discovery must not open a key")
    });
    assert!(report.cancelled);
}

#[test]
fn registry_entry_limit_stops_before_reading_the_next_value_and_closes_the_key() {
    let registry = FakeRegistry::new(vec![Ok("Ubuntu".into()); MAX_ENTRIES + 1]);
    let read = registry.read.clone();
    let closed = registry.closed.clone();
    let report = read_using(&CancelToken::default(), || Ok(registry));
    assert_eq!(report.items.len(), MAX_ENTRIES);
    assert_eq!(read.load(Ordering::SeqCst), MAX_ENTRIES);
    assert_eq!(closed.load(Ordering::SeqCst), 1);
    assert!(report.errors[0].contains("stopped"));
}

#[test]
fn registry_name_decoding_checks_received_bytes_and_retains_native_units() {
    let native = [0xd800, b'x' as u16, 0, 0xeeee];
    assert_eq!(
        decode_name(&native, 6).unwrap(),
        OsString::from_wide(&native[..2])
    );
    for (buffer, bytes) in [
        (&native[..], 5),
        (&native[..], 10),
        (&native[..], 4),
        (&native[..], 0),
        (&[0u16][..], 2),
        (&[b'a' as u16, 0, b'b' as u16, 0][..], 8),
    ] {
        assert!(decode_name(buffer, bytes).is_err(), "{buffer:?}, {bytes}");
    }
}
