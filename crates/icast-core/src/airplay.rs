// SPDX-License-Identifier: GPL-3.0-only
//! AirPlay wireless receiver validation, integrity verification and lifecycle.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use icast_protocol::AirPlayProfile;
use sha2::{Digest, Sha256};

use crate::native_abi::NativeCore;

const WIRELESS_HOST_SHA256: &str = env!("ICAST_WIRELESS_HOST_SHA256");

pub fn validate_receiver_name(raw: &str) -> Result<String, String> {
    let name = raw.trim();
    if name.is_empty()
        || name.len() > 48
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
    {
        return Err("接收名称可用中英文、数字、空格、短横线和下划线，最长 48 字节。".to_string());
    }
    Ok(name.to_string())
}

fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|_| {
        format!(
            "缺少无线组件 {}，请完整解压软件包。",
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
        )
    })?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取无线组件失败: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn check_runtime(kernel_dir: &Path) -> Result<(), String> {
    let wireless_dir = kernel_dir.join("Wireless");
    let host_exe = wireless_dir.join("iPhoneMirror.WirelessHost.exe");
    let host_hash = file_sha256(&host_exe)?;
    if !host_hash.eq_ignore_ascii_case(WIRELESS_HOST_SHA256) {
        return Err("无线组件校验失败：iPhoneMirror.WirelessHost.exe".to_string());
    }

    let sums_path = wireless_dir.join("licenses").join("SHA256SUMS.txt");
    let sums = fs::read_to_string(&sums_path)
        .map_err(|_| "缺少无线组件清单 Wireless/licenses/SHA256SUMS.txt".to_string())?;
    let mut checked_dlls = 0usize;
    for line in sums.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(expected_hash), Some(rel)) = (parts.next(), parts.next()) else {
            return Err("无线组件校验清单格式无效。".to_string());
        };
        let Some(file_name) = rel.strip_prefix("bin/x64/") else {
            return Err("无线组件校验清单条目无效。".to_string());
        };
        let dll_path = wireless_dir.join(file_name);
        let actual_hash = file_sha256(&dll_path)?;
        if !actual_hash.eq_ignore_ascii_case(expected_hash) {
            return Err(format!("无线组件校验失败：{file_name}"));
        }
        checked_dlls += 1;
    }
    if checked_dlls == 0 {
        return Err("无线组件清单为空。".to_string());
    }

    let mut cmd = Command::new(&host_exe);
    cmd.arg("--check-runtime")
        .current_dir(&wireless_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("无法启动无线接收器：{e}"))?;
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(status) = child.try_wait().map_err(|e| format!("无线组件检查失败：{e}"))? {
            if status.success() {
                return Ok(());
            }
            return Err(format!(
                "无线组件无法加载，错误码 {}",
                status.code().unwrap_or(-1)
            ));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("无线组件检查超时。".to_string());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

pub fn start(
    core: &NativeCore,
    kernel_dir: &Path,
    name: &str,
    profile: AirPlayProfile,
    compatibility_mode: bool,
) -> Result<(), String> {
    check_runtime(kernel_dir)?;
    let valid_name = validate_receiver_name(name)?;
    let (width, height, fps) = profile.capabilities();
    let host = kernel_dir
        .join("Wireless")
        .join("iPhoneMirror.WirelessHost.exe");
    std::env::set_var(
        "ICAST_WIRELESS_HOST_MODE",
        if compatibility_mode {
            "mirror"
        } else {
            "combined"
        },
    );
    core.wireless_receiver_start_ex(&valid_name, &host, width, height, fps)
        .map_err(|e| e.to_string())
}

pub fn ready(core: &NativeCore) -> Result<bool, String> {
    let (running, ready) = core.wireless_receiver_status().map_err(|e| e.to_string())?;
    if !running {
        return Err("无线接收器已退出，请检查网络和端口占用。".to_string());
    }
    Ok(ready)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receiver_name_validation() {
        assert_eq!(validate_receiver_name(" iCast ").unwrap(), "iCast");
        assert_eq!(validate_receiver_name("我的电脑_01-客厅").unwrap(), "我的电脑_01-客厅");
        assert!(validate_receiver_name("   ").is_err());
        assert!(validate_receiver_name("Bad/Name").is_err());
        assert!(validate_receiver_name(&"a".repeat(49)).is_err());
    }
}
