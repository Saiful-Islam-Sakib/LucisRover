use std::{
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
};

use windows::{
    Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE, HLOCAL, LocalFree},
        Security::{
            Authorization::ConvertSidToStringSidW, GetTokenInformation, TOKEN_QUERY, TOKEN_USER,
            TokenUser,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    },
    core::PWSTR,
};

struct SidText(PWSTR);

impl Drop for SidText {
    fn drop(&mut self) {
        // SAFETY: this is the unchanged allocation returned by ConvertSidToStringSidW.
        unsafe { LocalFree(Some(HLOCAL(self.0.0.cast()))) };
    }
}

pub fn current_user_sid() -> io::Result<String> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo process handle is valid and the output is writable.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }
        .map_err(crate::error::io_error)?;
    if token.is_invalid() {
        return Err(io::Error::other(
            "The current-user token handle is invalid.",
        ));
    }
    // SAFETY: successful OpenProcessToken transferred this valid handle to us.
    let token = unsafe { OwnedHandle::from_raw_handle(token.0) };
    let mut size = 0;
    // SAFETY: the first query has no buffer and returns only the required size.
    let query = unsafe {
        GetTokenInformation(HANDLE(token.as_raw_handle()), TokenUser, None, 0, &mut size)
    };
    if let Err(error) = query
        && error.code() != ERROR_INSUFFICIENT_BUFFER.to_hresult()
    {
        return Err(crate::error::io_error(error));
    }
    if size < size_of::<TOKEN_USER>() as u32 || size > 64 * 1024 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The current-user token size is invalid.",
        ));
    }
    let mut buffer = vec![0_usize; (size as usize).div_ceil(size_of::<usize>())];
    let capacity = size;
    // SAFETY: pointer-sized storage is aligned for TOKEN_USER and covers capacity bytes.
    // The token handle and returned-size output remain owned throughout this call.
    unsafe {
        GetTokenInformation(
            HANDLE(token.as_raw_handle()),
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            capacity,
            &mut size,
        )
    }
    .map_err(crate::error::io_error)?;
    if size < size_of::<TOKEN_USER>() as u32 || size > capacity {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The current-user token result is truncated.",
        ));
    }
    // SAFETY: a successful query initialized this aligned TOKEN_USER and its SID in buffer.
    let user = unsafe { &*buffer.as_ptr().cast::<TOKEN_USER>() };
    let mut text = PWSTR::null();
    // SAFETY: the SID remains in the retained query buffer and text is a valid output.
    unsafe { ConvertSidToStringSidW(user.User.Sid, &mut text) }.map_err(crate::error::io_error)?;
    if text.is_null() {
        return Err(io::Error::other("The current-user SID result is missing."));
    }
    let text = SidText(text);
    // SAFETY: the API returned an owned, terminated UTF-16 SID string.
    unsafe { text.0.to_string() }.map_err(io::Error::other)
}
