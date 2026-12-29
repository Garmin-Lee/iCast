// SPDX-License-Identifier: GPL-3.0-only
//! Minimal Windows WinHTTP client with automatic system proxy detection and
//! HTTPS-only redirect policy.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use sha2::{Digest, Sha256};

use crate::{Result, UpdateError};

const MAX_JSON_BYTES: usize = 2 * 1024 * 1024;
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;

pub fn validate_github_https_url(url: &str) -> Result<ParsedUrl> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| UpdateError::UntrustedUrl(url.to_string()))?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if host_port.is_empty() || host_port.contains('@') {
        return Err(UpdateError::UntrustedUrl(url.to_string()));
    }
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h,
            p.parse::<u16>()
                .map_err(|_| UpdateError::UntrustedUrl(url.to_string()))?,
        ),
        None => (host_port, 443u16),
    };
    let host_lower = host.to_ascii_lowercase();
    let allowed = matches!(
        host_lower.as_str(),
        "api.github.com"
            | "github.com"
            | "objects.githubusercontent.com"
            | "release-assets.githubusercontent.com"
            | "codeload.github.com"
    ) || host_lower.ends_with(".githubusercontent.com");
    if !allowed {
        return Err(UpdateError::UntrustedUrl(url.to_string()));
    }
    Ok(ParsedUrl {
        host: host_lower,
        port,
        path: path.to_string(),
    })
}

#[derive(Debug, Clone)]
pub struct ParsedUrl {
    pub host: String,
    pub port: u16,
    pub path: String,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use windows::core::{PCWSTR, PWSTR};
    use windows::Win32::Networking::WinHttp::{
        WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
        WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_FLAG_SECURE, WINHTTP_OPTION_REDIRECT_POLICY,
        WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP, WINHTTP_QUERY_CONTENT_LENGTH,
        WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
    };

    struct WinHttpHandle(*mut c_void);
    impl Drop for WinHttpHandle {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = WinHttpCloseHandle(self.0);
                }
            }
        }
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn open_request(
        url: &str,
        user_agent: &str,
        extra_headers: &str,
    ) -> Result<(WinHttpHandle, WinHttpHandle, WinHttpHandle, u64)> {
        let parsed = validate_github_https_url(url)?;
        let ua = wide_nul(user_agent);
        let session = unsafe {
            WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            )
        };
        if session.is_null() {
            return Err(UpdateError::Http(format!(
                "WinHttpOpen failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let session = WinHttpHandle(session);
        unsafe {
            let _ = WinHttpSetTimeouts(session.0, 10_000, 15_000, 30_000, 60_000);
            let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
            let _ = WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_REDIRECT_POLICY,
                Some(&policy.to_ne_bytes()),
            );
        }

        let host_w = wide_nul(&parsed.host);
        let connect = unsafe { WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), parsed.port, 0) };
        if connect.is_null() {
            return Err(UpdateError::Http(format!(
                "WinHttpConnect failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let connect = WinHttpHandle(connect);

        let method_w = wide_nul("GET");
        let path_w = wide_nul(&parsed.path);
        let request = unsafe {
            WinHttpOpenRequest(
                connect.0,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            )
        };
        if request.is_null() {
            return Err(UpdateError::Http(format!(
                "WinHttpOpenRequest failed: {}",
                std::io::Error::last_os_error()
            )));
        }
        let request = WinHttpHandle(request);

        let headers_w = if extra_headers.is_empty() {
            None
        } else {
            Some(wide_nul(extra_headers))
        };
        let header_slice = headers_w
            .as_ref()
            .map(|w| &w[..w.len().saturating_sub(1)]);

        unsafe {
            WinHttpSendRequest(request.0, header_slice, None, 0, 0, 0).map_err(|e| {
                UpdateError::Http(format!("WinHttpSendRequest failed: {e}"))
            })?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| {
                UpdateError::Http(format!("WinHttpReceiveResponse failed: {e}"))
            })?;
        }

        let mut status_code: u32 = 0;
        let mut status_len = std::mem::size_of::<u32>() as u32;
        unsafe {
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut c_void),
                &mut status_len,
                std::ptr::null_mut(),
            )
            .map_err(|e| UpdateError::Http(format!("WinHttpQueryHeaders(status) failed: {e}")))?;
        }
        if status_code < 200 || status_code >= 300 {
            return Err(UpdateError::HttpStatus(status_code));
        }

        let mut content_length: u64 = 0;
        let mut cl_buf = [0u16; 32];
        let mut cl_bytes = (cl_buf.len() * 2) as u32;
        unsafe {
            if WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_CONTENT_LENGTH,
                PCWSTR::null(),
                Some(cl_buf.as_mut_ptr() as *mut c_void),
                &mut cl_bytes,
                std::ptr::null_mut(),
            )
            .is_ok()
            {
                let units = (cl_bytes as usize) / 2;
                let s = String::from_utf16_lossy(&cl_buf[..units]);
                if let Ok(parsed_len) = s.trim().parse::<u64>() {
                    content_length = parsed_len;
                }
            }
        }
        let _ = PWSTR::null();
        Ok((session, connect, request, content_length))
    }

    pub fn get_text(url: &str, user_agent: &str, accept: &str) -> Result<String> {
        let headers = if accept.is_empty() {
            String::new()
        } else {
            format!("Accept: {accept}\r\n")
        };
        let (_s, _c, req, _) = open_request(url, user_agent, &headers)?;
        let mut out = Vec::new();
        let mut buf = [0u8; 16 * 1024];
        loop {
            let mut available = 0u32;
            unsafe {
                WinHttpQueryDataAvailable(req.0, &mut available)
                    .map_err(|e| UpdateError::Http(format!("WinHttpQueryDataAvailable: {e}")))?;
            }
            if available == 0 {
                break;
            }
            let want = (available as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, want, &mut read)
                    .map_err(|e| UpdateError::Http(format!("WinHttpReadData: {e}")))?;
            }
            if read == 0 {
                break;
            }
            if out.len() + read as usize > MAX_JSON_BYTES {
                return Err(UpdateError::Http("响应体超出安全上限".to_string()));
            }
            out.extend_from_slice(&buf[..read as usize]);
        }
        String::from_utf8(out).map_err(|e| UpdateError::Http(format!("响应 UTF-8 无效: {e}")))
    }

    pub fn download_file(
        url: &str,
        user_agent: &str,
        destination: &Path,
        cancel: &AtomicBool,
        on_progress: &mut dyn FnMut(u64, u64),
    ) -> Result<String> {
        let (_s, _c, req, total) = open_request(url, user_agent, "Accept: application/octet-stream\r\n")?;
        if total > MAX_ASSET_BYTES {
            return Err(UpdateError::Http("更新包体积超出安全上限".to_string()));
        }
        if let Some(parent) = destination.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = File::create(destination)?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut buf = vec![0u8; 64 * 1024];
        on_progress(0, total);
        loop {
            if cancel.load(Ordering::Relaxed) {
                drop(file);
                let _ = std::fs::remove_file(destination);
                return Err(UpdateError::Cancelled);
            }
            let mut available = 0u32;
            unsafe {
                WinHttpQueryDataAvailable(req.0, &mut available)
                    .map_err(|e| UpdateError::Http(format!("WinHttpQueryDataAvailable: {e}")))?;
            }
            if available == 0 {
                break;
            }
            let want = (available as usize).min(buf.len()) as u32;
            let mut read = 0u32;
            unsafe {
                WinHttpReadData(req.0, buf.as_mut_ptr() as *mut c_void, want, &mut read)
                    .map_err(|e| UpdateError::Http(format!("WinHttpReadData: {e}")))?;
            }
            if read == 0 {
                break;
            }
            downloaded += read as u64;
            if downloaded > MAX_ASSET_BYTES {
                drop(file);
                let _ = std::fs::remove_file(destination);
                return Err(UpdateError::Http("下载体积超出安全上限".to_string()));
            }
            let slice = &buf[..read as usize];
            file.write_all(slice)?;
            hasher.update(slice);
            on_progress(downloaded, total.max(downloaded));
        }
        file.flush()?;
        Ok(hex::encode(hasher.finalize()))
    }
}

#[cfg(windows)]
pub use imp::{download_file, get_text};

#[cfg(not(windows))]
pub fn get_text(_url: &str, _user_agent: &str, _accept: &str) -> Result<String> {
    Err(UpdateError::Http("WinHTTP is only available on Windows".to_string()))
}

#[cfg(not(windows))]
pub fn download_file(
    _url: &str,
    _user_agent: &str,
    _destination: &Path,
    _cancel: &AtomicBool,
    _on_progress: &mut dyn FnMut(u64, u64),
) -> Result<String> {
    Err(UpdateError::Http("WinHTTP is only available on Windows".to_string()))
}
