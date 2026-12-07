//! Cancellation is a separate outcome, not Interrupted (which copy loops may retry forever).

use std::io::{self, Read, Write};

pub(crate) const COPY_CHUNK: usize = 256 * 1024;

pub(crate) fn pump(
    from: &mut dyn Read,
    to: &mut dyn Write,
    keep_going: &dyn Fn() -> bool,
    written: &mut dyn FnMut(u64),
) -> io::Result<bool> {
    let mut buffer = vec![0; COPY_CHUNK];
    loop {
        if !keep_going() {
            return Ok(false);
        }
        let count = match from.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        if count == 0 {
            return Ok(true);
        }
        to.write_all(&buffer[..count])?;
        written(count as u64);
    }
}
