use std::io;
use windows::Win32::{
    Foundation::{E_ABORT, ERROR_CANCELLED, ERROR_OPERATION_ABORTED, ERROR_REQUEST_ABORTED},
    UI::Shell::{
        COPYENGINE_E_ACCESS_DENIED_DEST, COPYENGINE_E_ACCESS_DENIED_SRC, COPYENGINE_E_CANCELLED,
        COPYENGINE_E_SHARING_VIOLATION_DEST, COPYENGINE_E_SHARING_VIOLATION_SRC,
        COPYENGINE_E_USER_CANCELLED,
    },
};

pub fn io_error(e: windows::core::Error) -> io::Error {
    let result = e.code();
    let code = result.0 as u32;
    let native_cancel = code & 0xFFFF_0000 == 0x8007_0000
        && [
            ERROR_CANCELLED.0,
            ERROR_OPERATION_ABORTED.0,
            ERROR_REQUEST_ABORTED.0,
        ]
        .contains(&(code & 0xFFFF));
    if native_cancel
        || [E_ABORT, COPYENGINE_E_CANCELLED, COPYENGINE_E_USER_CANCELLED].contains(&result)
    {
        io::Error::new(io::ErrorKind::Interrupted, e.message())
    } else if [
        COPYENGINE_E_SHARING_VIOLATION_DEST,
        COPYENGINE_E_SHARING_VIOLATION_SRC,
    ]
    .contains(&result)
    {
        io::Error::from_raw_os_error(32)
    } else if [
        COPYENGINE_E_ACCESS_DENIED_DEST,
        COPYENGINE_E_ACCESS_DENIED_SRC,
    ]
    .contains(&result)
    {
        io::Error::from_raw_os_error(5)
    } else if code & 0xFFFF_0000 == 0x8007_0000 {
        io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        io::Error::other(format!("{} (HRESULT 0x{code:08X})", e.message()))
    }
}
