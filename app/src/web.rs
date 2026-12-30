//! Fetches small answers over HTTPS with what Windows has for that, including its proxy settings. Sends no cookies and nothing
//! about the user or this PC.

use std::ffi::c_void;
use windows::{
    Win32::Networking::WinHttp::{
        INTERNET_DEFAULT_HTTPS_PORT, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_DISABLE_COOKIES, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE, WINHTTP_OPTION_REDIRECT_POLICY, WINHTTP_OPTION_REDIRECT_POLICY_NEVER, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE, WinHttpCloseHandle,
        WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetOption, WinHttpSetTimeouts,
    },
    core::{Error, HSTRING, PCWSTR, w},
};

const MOST: usize = 2 << 20;
const PATIENCE: i32 = 6000;

#[derive(Debug, PartialEq, Eq)]
pub enum Trouble {
    /// no connection, or none that is safe
    Offline,
    /// the service answered with this instead
    Status(u32),
    /// something that cannot be understood
    Nonsense,
}

struct Handle(*mut c_void);

impl Handle {
    fn new(h: *mut c_void) -> Result<Self, Trouble> {
        if h.is_null() { Err(Trouble::Offline) } else { Ok(Self(h)) }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = unsafe { WinHttpCloseHandle(self.0) };
    }
}

impl From<Error> for Trouble {
    fn from(_: Error) -> Self {
        Self::Offline
    }
}

type Answer = (u32, Vec<u8>);

/// `path` with everything after the "?" encoded by `encode`.
pub fn get(host: &str, path: &str) -> Result<serde_json::Value, Trouble> {
    match request(host, path, true)? {
        (200, body) => serde_json::from_slice(&body).map_err(|_| Trouble::Nonsense),
        (status, _) => Err(Trouble::Status(status)),
    }
}

/// Whatever is there. Does not follow to another address, which may be with someone else.
pub fn page(host: &str, path: &str) -> Result<Answer, Trouble> {
    request(host, path, false)
}

fn request(host: &str, path: &str, follow: bool) -> Result<Answer, Trouble> {
    unsafe {
        let session = Handle::new(WinHttpOpen(w!("desktop-search/0.1"), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, PCWSTR::null(), PCWSTR::null(), 0))?;
        WinHttpSetTimeouts(session.0, PATIENCE, PATIENCE, PATIENCE, PATIENCE)?;
        let connection = Handle::new(WinHttpConnect(session.0, &HSTRING::from(host), INTERNET_DEFAULT_HTTPS_PORT, 0))?;
        let request = Handle::new(WinHttpOpenRequest(connection.0, w!("GET"), &HSTRING::from(path), PCWSTR::null(), PCWSTR::null(), std::ptr::null(), WINHTTP_FLAG_SECURE))?;
        WinHttpSetOption(Some(request.0), WINHTTP_OPTION_DISABLE_FEATURE, Some(&WINHTTP_DISABLE_COOKIES.to_ne_bytes()))?;
        if !follow {
            WinHttpSetOption(Some(request.0), WINHTTP_OPTION_REDIRECT_POLICY, Some(&WINHTTP_OPTION_REDIRECT_POLICY_NEVER.to_ne_bytes()))?;
        }
        WinHttpSendRequest(request.0, None, None, 0, 0, 0)?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;
        let (mut status, mut size) = (0u32, 4u32);
        WinHttpQueryHeaders(request.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, PCWSTR::null(), Some((&raw mut status).cast()), &mut size, std::ptr::null_mut())?;
        let mut body = vec![];
        let mut part = [0u8; 16 * 1024];
        loop {
            let mut n = 0;
            WinHttpReadData(request.0, part.as_mut_ptr().cast(), part.len() as u32, &mut n)?;
            if n == 0 {
                break;
            }
            body.extend(&part[..n as usize]);
            if body.len() > MOST {
                return Err(Trouble::Nonsense);
            }
        }
        Ok((status, body))
    }
}

/// For use in an address.
pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn nothing_typed_can_change_the_address() {
        assert_eq!(super::encode("a ü/?&=#%\n"), "a%20%C3%BC%2F%3F%26%3D%23%25%0A");
    }
}
