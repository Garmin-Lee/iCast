// SPDX-License-Identifier: GPL-3.0-only
//! Observes the cross-process USB recovery active marker owned by `icast-recovery.exe`.

use std::fs;
use std::path::Path;
use std::time::SystemTime;

#[cfg(windows)]
pub fn is_pending() -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};

    let name: Vec<u16> = r"Local\iCast.UsbRecovery.Active.v1"
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        match OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(name.as_ptr())) {
            Ok(handle) => {
                let _ = CloseHandle(handle);
                true
            }
            Err(_) => false,
        }
    }
}

#[cfg(not(windows))]
pub fn is_pending() -> bool {
    false
}

pub fn latest_failure(logs_dir: &Path, since: SystemTime) -> Option<String> {
    let entries = fs::read_dir(logs_dir).ok()?;
    let mut latest_time = since;
    let mut latest_path = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if !name_str.starts_with("recovery-") || !name_str.ends_with(".result.txt") {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            if let Ok(modified) = meta.modified() {
                if modified > latest_time {
                    latest_time = modified;
                    latest_path = Some(entry.path());
                }
            }
        }
    }
    let path = latest_path?;
    let text = fs::read_to_string(path).ok()?;
    if text.starts_with("Result=FAILED") {
        Some("设备恢复未完成，请重新插拔数据线后重试。".to_string())
    } else {
        None
    }
}
