use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream},
    thread,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
    NetworkManagement::IpHelper::{
        GetExtendedTcpTable, MIB_TCP_STATE_ESTAB, MIB_TCP_STATE_LISTEN, TCP_TABLE_OWNER_PID_ALL,
    },
    Networking::WinSock::AF_INET,
};

const MAX_TABLE_BYTES: usize = 4 * 1024 * 1024;
const ROW_WORDS: usize = 6;

struct Row {
    state: u32,
    local: SocketAddrV4,
    remote: SocketAddrV4,
    process: u32,
}

/// Checks the server end of an already-connected socket before sending credentials.
/// The caller must retain the original expected process handle throughout the request.
pub fn verify_loopback_peer(stream: &TcpStream, expected_process: u32) -> io::Result<()> {
    if expected_process == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The expected control process has no identity.",
        ));
    }
    let (SocketAddr::V4(local), SocketAddr::V4(peer)) = (stream.local_addr()?, stream.peer_addr()?)
    else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Owned control requires an IPv4 loopback connection.",
        ));
    };
    if local.ip() != &Ipv4Addr::LOCALHOST || peer.ip() != &Ipv4Addr::LOCALHOST {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Owned control must not send credentials outside loopback.",
        ));
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        if let Some(row) = table()?.into_iter().find(|row| {
            row.state == MIB_TCP_STATE_ESTAB.0 as u32 && row.local == peer && row.remote == local
        }) {
            return if row.process == expected_process {
                Ok(())
            } else {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "The connected control peer is not the expected owned process.",
                ))
            };
        }
        if Instant::now() >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "The connected control peer's process identity could not be confirmed.",
            ));
        }
        thread::sleep(Duration::from_millis(10));
    }
}

/// A fallback when a private server's startup endpoint has left its bounded log tail.
pub fn loopback_listener(expected_process: u32) -> io::Result<Option<u16>> {
    if expected_process == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The expected control process has no identity.",
        ));
    }
    let mut listeners = table()?.into_iter().filter(|row| {
        row.process == expected_process
            && row.state == MIB_TCP_STATE_LISTEN.0 as u32
            && row.local.ip() == &Ipv4Addr::LOCALHOST
    });
    let port = listeners.next().map(|row| row.local.port());
    if listeners.next().is_some() {
        return Err(io::Error::other(
            "The owned process has multiple loopback listeners; its control endpoint is ambiguous.",
        ));
    }
    Ok(port)
}

fn table() -> io::Result<Vec<Row>> {
    let mut size = 0;
    // SAFETY: the null output requests only the required size; size is valid writable storage.
    let result = unsafe {
        GetExtendedTcpTable(
            None,
            &mut size,
            false,
            AF_INET.0 as u32,
            TCP_TABLE_OWNER_PID_ALL,
            0,
        )
    };
    if result != ERROR_INSUFFICIENT_BUFFER.0 && result != ERROR_SUCCESS.0 {
        return Err(io::Error::from_raw_os_error(result as i32));
    }
    for _ in 0..3 {
        let bytes = size as usize;
        if !(4..=MAX_TABLE_BYTES).contains(&bytes) {
            return Err(io::Error::other(
                "The TCP ownership table exceeds its supported bound.",
            ));
        }
        let mut words = vec![0u32; bytes.div_ceil(size_of::<u32>())];
        // SAFETY: DWORD storage supplies the table's alignment and at least size writable bytes.
        // No pointer into the buffer is retained or interpreted before success and count checks.
        let result = unsafe {
            GetExtendedTcpTable(
                Some(words.as_mut_ptr().cast()),
                &mut size,
                false,
                AF_INET.0 as u32,
                TCP_TABLE_OWNER_PID_ALL,
                0,
            )
        };
        if result == ERROR_SUCCESS.0 {
            return decode_table(&words);
        }
        if result != ERROR_INSUFFICIENT_BUFFER.0 {
            return Err(io::Error::from_raw_os_error(result as i32));
        }
    }
    Err(io::Error::other(
        "The TCP ownership table kept changing during inspection.",
    ))
}

fn decode_table(words: &[u32]) -> io::Result<Vec<Row>> {
    let count = *words
        .first()
        .ok_or_else(|| io::Error::other("The TCP ownership table is missing."))?;
    let end = (count as usize)
        .checked_mul(ROW_WORDS)
        .and_then(|count| count.checked_add(1))
        .filter(|end| *end <= words.len())
        .ok_or_else(|| io::Error::other("The TCP ownership table contains incomplete rows."))?;
    let (rows, _) = words[1..end].as_chunks::<ROW_WORDS>();
    Ok(rows
        .iter()
        .map(|row| Row {
            state: row[0],
            local: SocketAddrV4::new(
                Ipv4Addr::from(row[1].to_ne_bytes()),
                u16::from_be((row[2] & 0xffff) as u16),
            ),
            remote: SocketAddrV4::new(
                Ipv4Addr::from(row[3].to_ne_bytes()),
                u16::from_be((row[4] & 0xffff) as u16),
            ),
            process: row[5],
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn connected_peer_must_belong_to_the_retained_process_not_merely_the_right_port() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (_server, _) = listener.accept().unwrap();
        verify_loopback_peer(&client, std::process::id()).unwrap();
        assert_eq!(
            verify_loopback_peer(&client, u32::MAX).unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn missing_or_truncated_native_tables_cannot_confirm_ownership() {
        assert!(decode_table(&[]).is_err());
        assert!(decode_table(&[1, 5, 0, 0, 0, 0]).is_err());
        assert!(decode_table(&[u32::MAX]).is_err());
    }

    #[test]
    fn multiple_owned_listeners_cannot_be_guessed_as_a_control_endpoint() {
        let _first = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let _second = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        assert!(
            loopback_listener(std::process::id())
                .unwrap_err()
                .to_string()
                .contains("multiple loopback listeners")
        );
    }
}
