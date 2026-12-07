use crate::osfs;
use std::{
    fs::File,
    io,
    io::{Read, Seek},
    path::Path,
};
use xxhash_rust::xxh3::Xxh3;

/// XXH3-128 of a file's contents. `keep_going()` is polled between chunks; returning false
/// aborts with `ErrorKind::Interrupted`.
pub fn hash_file(path: &Path, keep_going: &mut dyn FnMut() -> bool) -> io::Result<u128> {
    let mut file = osfs::open(path)?;
    hash_reader(&mut file, keep_going)
}

fn hash_reader(reader: &mut impl Read, keep_going: &mut dyn FnMut() -> bool) -> io::Result<u128> {
    let mut hasher = Xxh3::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(hasher.digest128());
        }
        hasher.update(&buf[..n]);
        if !keep_going() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
    }
}

/// Whether two files have identical contents (sizes compared first).
pub fn same_contents(a: &Path, b: &Path, keep_going: &mut dyn FnMut() -> bool) -> io::Result<bool> {
    same_open_files(
        &mut osfs::open_snapshot(a)?,
        &mut osfs::open_snapshot(b)?,
        keep_going,
    )
}

pub fn same_open_files(
    a: &mut File,
    b: &mut File,
    keep_going: &mut dyn FnMut() -> bool,
) -> io::Result<bool> {
    if a.metadata()?.len() != b.metadata()?.len() {
        return Ok(false);
    }
    a.rewind()?;
    b.rewind()?;
    Ok(hash_reader(a, keep_going)? == hash_reader(b, keep_going)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn compares_contents() {
        let dir = crate::testutil::TempDir::new("verify");
        let (a, b, c) = (
            dir.path().join("a"),
            dir.path().join("b"),
            dir.path().join("c"),
        );
        fs::write(&a, b"hello world").unwrap();
        fs::write(&b, b"hello world").unwrap();
        fs::write(&c, b"hello there").unwrap();
        assert!(same_contents(&a, &b, &mut || true).unwrap());
        assert!(!same_contents(&a, &c, &mut || true).unwrap());
    }
}
