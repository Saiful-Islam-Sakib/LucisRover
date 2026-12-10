//! Raw NTFS enumeration transport; record decoding and index models remain consumer-owned.

/// Supplies native MFT batches for `drive`. The consumer returns the next record cursor,
/// or `None` to stop. Opening the volume requires administrator rights.
pub fn enumerate_buffers(
    drive: char,
    mut sink: impl FnMut(&[u8]) -> Option<u64>,
) -> Result<(), String> {
    use std::{ffi::c_void, mem::size_of};
    use windows::{
        Win32::{
            Foundation::{CloseHandle, ERROR_HANDLE_EOF},
            Storage::FileSystem::{
                CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
                OPEN_EXISTING,
            },
            System::{
                IO::DeviceIoControl,
                Ioctl::{
                    FSCTL_ENUM_USN_DATA, FSCTL_QUERY_USN_JOURNAL, MFT_ENUM_DATA_V0,
                    USN_JOURNAL_DATA_V0,
                },
            },
        },
        core::PCWSTR,
    };

    if !drive.is_ascii_alphabetic() {
        return Err(format!("Invalid drive letter: {drive}"));
    }
    let path: Vec<u16> = format!(r"\\.\{drive}:")
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // SAFETY: the terminated validated volume name remains live; success transfers the handle.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            0x8000_0000,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("Couldn't open drive {drive}: {e}"))?;
    struct Guard(windows::Win32::Foundation::HANDLE);
    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the guard owns this one successful volume handle and closes it once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
    let handle = Guard(handle);

    let mut journal = USN_JOURNAL_DATA_V0::default();
    let mut returned = 0u32;
    // SAFETY: the live volume and initialized native journal/count outputs cover their byte sizes.
    let high = unsafe {
        DeviceIoControl(
            handle.0,
            FSCTL_QUERY_USN_JOURNAL,
            None,
            0,
            Some((&mut journal as *mut USN_JOURNAL_DATA_V0).cast::<c_void>()),
            size_of::<USN_JOURNAL_DATA_V0>() as u32,
            Some(&mut returned),
            None,
        )
    }
    .map(|_| journal.NextUsn)
    .unwrap_or(i64::MAX);

    let mut med = MFT_ENUM_DATA_V0 {
        StartFileReferenceNumber: 0,
        LowUsn: 0,
        HighUsn: high,
    };
    // u64 storage keeps the records 8-byte aligned.
    let mut buf = vec![0u64; 1 << 17];
    let bytes_len = buf.len() * 8;
    loop {
        // SAFETY: the native request and aligned initialized output cover the supplied sizes,
        // and the live volume handle remains owned throughout this synchronous call.
        let r = unsafe {
            DeviceIoControl(
                handle.0,
                FSCTL_ENUM_USN_DATA,
                Some((&med as *const MFT_ENUM_DATA_V0).cast::<c_void>()),
                size_of::<MFT_ENUM_DATA_V0>() as u32,
                Some(buf.as_mut_ptr().cast()),
                bytes_len as u32,
                Some(&mut returned),
                None,
            )
        };
        if let Err(e) = r {
            if e.code() == ERROR_HANDLE_EOF.to_hresult() {
                return Ok(());
            }
            return Err(format!("Couldn't read the file table of {drive}: {e}"));
        }
        // SAFETY: a successful enumeration reports the bytes written within its output buffer;
        // the initialized allocation stays borrowed until the consumer returns.
        let bytes: &[u8] =
            unsafe { std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), returned as usize) };
        if bytes.len() <= 8 {
            return Ok(());
        }
        let Some(next) = sink(bytes) else {
            return Ok(());
        };
        med.StartFileReferenceNumber = next;
    }
}
