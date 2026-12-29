// SPDX-License-Identifier: GPL-3.0-only
//! Apple USB driver detection and pinned per-device capture filter bootstrap.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::native_abi::{DiscoveredDevice, NativeCore};
use crate::recovery;

const DRIVER_HELPER_SHA256: &str =
    "87c44380c84268309924c5777e87232b27d249b2f78f351259ef516de8b8ee65";

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DriverOpResult {
    success: bool,
    #[allow(dead_code)]
    requires_replug: Option<bool>,
    message: Option<String>,
}

fn verified_helper(kernel_dir: &Path) -> Result<PathBuf, String> {
    let exe = kernel_dir.join("iPhoneMirror.Driver.exe");
    let mut file = File::open(&exe).map_err(|_| "缺少驱动组件 iPhoneMirror.Driver.exe，请重新解压完整软件包。".to_string())?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("读取驱动组件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hex::encode(hasher.finalize());
    if !digest.eq_ignore_ascii_case(DRIVER_HELPER_SHA256) {
        return Err("驱动组件完整性检查失败，请重新解压完整软件包。".to_string());
    }
    Ok(exe)
}

pub fn has_apple_driver() -> bool {
    let sys_root = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let store = sys_root
        .join("System32")
        .join("DriverStore")
        .join("FileRepository");
    let legacy = std::env::var_os("CommonProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files\Common Files"))
        .join("Apple")
        .join("Mobile Device Support")
        .join("Drivers");

    let infs = ["appleusb.inf", "usbaapl64.inf", "usbaapl.inf"];
    for inf in infs {
        if legacy.join(inf).is_file() {
            return true;
        }
    }
    if let Ok(entries) = fs::read_dir(&store) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            for inf in infs {
                if name.starts_with(&format!("{inf}_")) && entry.path().join(inf).is_file() {
                    return true;
                }
            }
        }
    }
    false
}

pub fn available(core: &NativeCore, device: &DiscoveredDevice) -> Result<bool, String> {
    core.is_libusb0_device_available(&device.udid)
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use windows::core::PCWSTR;
    use windows::Win32::Devices::DeviceAndDriverInstallation::{
        CM_Get_DevNode_Status, CM_Locate_DevNodeW, CM_DEVNODE_STATUS_FLAGS,
        CM_LOCATE_DEVNODE_FLAGS, CM_PROB, CR_SUCCESS, DN_STARTED,
    };
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_TIMEOUT};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE,
        KEY_READ, REG_SZ,
    };
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, ShellExecuteW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    struct RegKey(HKEY);
    impl Drop for RegKey {
        fn drop(&mut self) {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    fn enum_subkeys(parent: HKEY) -> Vec<String> {
        let mut names = Vec::new();
        let mut idx = 0u32;
        let mut buf = [0u16; 256];
        loop {
            let mut len = buf.len() as u32;
            let rc = unsafe {
                RegEnumKeyExW(
                    parent,
                    idx,
                    windows::core::PWSTR(buf.as_mut_ptr()),
                    &mut len,
                    None,
                    windows::core::PWSTR::null(),
                    None,
                    None,
                )
            };
            if rc.is_err() {
                break;
            }
            names.push(String::from_utf16_lossy(&buf[..len as usize]));
            idx += 1;
        }
        names
    }

    fn read_reg_sz(key: HKEY, value_name: &str) -> Option<String> {
        let name_w = wide_nul(value_name);
        let mut kind = REG_SZ;
        let mut buf = [0u16; 256];
        let mut bytes = (buf.len() * 2) as u32;
        let rc = unsafe {
            RegQueryValueExW(
                key,
                PCWSTR(name_w.as_ptr()),
                None,
                Some(&mut kind),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut bytes),
            )
        };
        if rc.is_err() || bytes < 2 {
            return None;
        }
        let units = (bytes as usize) / 2;
        let end = buf[..units].iter().position(|&c| c == 0).unwrap_or(units);
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    fn is_apple_vid_pid(name: &str) -> bool {
        let bytes = name.as_bytes();
        bytes.len() == 21
            && bytes[..17].eq_ignore_ascii_case(b"VID_05AC&PID_")
            && bytes[17..].iter().all(|b| b.is_ascii_hexdigit())
    }

    fn is_valid_instance(name: &str) -> bool {
        let bytes = name.as_bytes();
        (7..=39).contains(&bytes.len())
            && bytes[0].is_ascii_alphanumeric()
            && bytes
                .iter()
                .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
    }

    pub fn open_apple_support(kernel_dir: &Path) -> Result<(), String> {
        let exe = verified_helper(kernel_dir)?;
        let verb = wide_nul("open");
        let file = wide_nul(&exe.to_string_lossy());
        let dir = wide_nul(&kernel_dir.to_string_lossy());
        let res = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR(dir.as_ptr()),
                SW_SHOWNORMAL,
            )
        };
        if (res.0 as isize) <= 32 {
            return Err("未能打开 Apple USB 支持安装工具。".to_string());
        }
        Ok(())
    }

    pub fn find_physical_parent(udid: &str) -> Result<String, String> {
        let serial: String = udid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if !(8..=40).contains(&serial.len()) {
            return Err("设备标识无效。".to_string());
        }

        let usb_root = wide_nul(r"SYSTEM\CurrentControlSet\Enum\USB");
        let mut h_usb = HKEY::default();
        unsafe {
            RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(usb_root.as_ptr()),
                0,
                KEY_READ,
                &mut h_usb,
            )
            .ok()
            .map_err(|_| "无法读取 USB 设备状态。".to_string())?;
        }
        let h_usb = RegKey(h_usb);

        for hardware in enum_subkeys(h_usb.0) {
            if !is_apple_vid_pid(&hardware) {
                continue;
            }
            let hw_w = wide_nul(&hardware);
            let mut h_hw = HKEY::default();
            if unsafe { RegOpenKeyExW(h_usb.0, PCWSTR(hw_w.as_ptr()), 0, KEY_READ, &mut h_hw) }
                .is_err()
            {
                continue;
            }
            let h_hw = RegKey(h_hw);

            for instance in enum_subkeys(h_hw.0) {
                if !is_valid_instance(&instance) {
                    continue;
                }
                let inst_norm: String = instance
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_uppercase())
                    .collect();
                if inst_norm != serial {
                    continue;
                }
                let dev_path = format!(r"USB\{hardware}\{instance}");
                let mut dev_path_w = wide_nul(&dev_path);
                let mut node = 0u32;
                let mut status = CM_DEVNODE_STATUS_FLAGS(0);
                let mut problem = CM_PROB(0);
                let located = unsafe {
                    CM_Locate_DevNodeW(
                        &mut node,
                        windows::core::PWSTR(dev_path_w.as_mut_ptr()),
                        CM_LOCATE_DEVNODE_FLAGS(0),
                    )
                };
                if located != CR_SUCCESS {
                    continue;
                }
                let queried = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, node, 0) };
                if queried != CR_SUCCESS || (status.0 & DN_STARTED.0) == 0 {
                    continue;
                }
                let inst_w = wide_nul(&instance);
                let mut h_inst = HKEY::default();
                if unsafe {
                    RegOpenKeyExW(h_hw.0, PCWSTR(inst_w.as_ptr()), 0, KEY_READ, &mut h_inst)
                }
                .is_ok()
                {
                    let h_inst = RegKey(h_inst);
                    let service = read_reg_sz(h_inst.0, "Service").unwrap_or_default();
                    if !service.eq_ignore_ascii_case("usbccgp") {
                        return Err(
                            "当前 USB 父驱动不是 Windows 复合设备驱动，无法安全自动安装。请先恢复苹果官方驱动。"
                                .to_string(),
                        );
                    }
                    return Ok(dev_path);
                }
            }
        }
        Err("未找到所选 iPhone 的物理 USB 设备，请重新连接。".to_string())
    }

    pub fn ensure_for_device(
        core: &NativeCore,
        kernel_dir: &Path,
        device: &DiscoveredDevice,
        mut progress: impl FnMut(&str),
    ) -> Result<bool, String> {
        if !device.usb_connected {
            return Err("未选择 USB 设备。".to_string());
        }
        if recovery::is_pending() {
            progress("设备正在后台恢复，完成后可再次投屏");
            return Ok(false);
        }
        if available(core, device)? {
            progress("USB 采集接口已就绪");
            return Ok(true);
        }
        progress("正在为当前设备准备采集驱动…");
        let instance = find_physical_parent(&device.udid)?;
        let exe = verified_helper(kernel_dir)?;
        let serial: String = device
            .udid
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        let op = format!(
            "{:016x}{:016x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0),
            (std::process::id() as u64) ^ 0xA5A5_5A5A_1234_5678
        );
        let params = format!("--elevated-driver-operation Install \"{instance}\" {serial} {op}");

        let verb_w = wide_nul("runas");
        let file_w = wide_nul(&exe.to_string_lossy());
        let params_w = wide_nul(&params);
        let dir_w = wide_nul(&kernel_dir.to_string_lossy());

        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            lpVerb: PCWSTR(verb_w.as_ptr()),
            lpFile: PCWSTR(file_w.as_ptr()),
            lpParameters: PCWSTR(params_w.as_ptr()),
            lpDirectory: PCWSTR(dir_w.as_ptr()),
            nShow: SW_HIDE.0,
            ..Default::default()
        };

        progress("请确认 Windows 管理员弹窗，正在安装当前设备的采集驱动…");
        unsafe {
            if let Err(err) = ShellExecuteExW(&mut info) {
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    return Err("安装已取消".to_string());
                }
                return Err(format!("Windows 未启动驱动安装：{err}"));
            }
        }
        if info.hProcess.is_invalid() {
            return Err("Windows 未返回驱动安装进程句柄。".to_string());
        }
        let wait = unsafe { WaitForSingleObject(info.hProcess, 300_000) };
        let mut exit_code = 1u32;
        unsafe {
            let _ = GetExitCodeProcess(info.hProcess, &mut exit_code);
            let _ = CloseHandle(info.hProcess);
        }
        let _ = std::ptr::null::<c_void>();
        if wait == WAIT_TIMEOUT {
            return Err("驱动安装仍在进行，请等待完成后重试。".to_string());
        }

        let program_data = std::env::var_os("ProgramData")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
        let result_path = program_data
            .join("iPhoneMirror.Driver")
            .join("Operations")
            .join(&op)
            .join("result.json");
        let text = fs::read_to_string(&result_path)
            .map_err(|_| format!("驱动安装未返回结果，退出码 {exit_code}"))?;
        let parsed: DriverOpResult =
            serde_json::from_str(&text).map_err(|e| format!("无法解析驱动安装结果：{e}"))?;
        if !parsed.success || exit_code != 0 {
            return Err(parsed
                .message
                .unwrap_or_else(|| format!("驱动安装失败，退出码 {exit_code}")));
        }

        progress("驱动安装成功，正在等待设备重新连接…");
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_secs(1));
            if available(core, device).unwrap_or(false) {
                progress("USB 采集接口已就绪");
                return Ok(true);
            }
        }
        progress("驱动已安装，请重新插拔数据线、解锁手机后再次开始投屏。");
        Ok(false)
    }
}

#[cfg(windows)]
pub use win_impl::{ensure_for_device, open_apple_support};

#[cfg(not(windows))]
pub fn open_apple_support(_kernel_dir: &Path) -> Result<(), String> {
    Err("仅支持 Windows".to_string())
}

#[cfg(not(windows))]
pub fn ensure_for_device(
    _core: &NativeCore,
    _kernel_dir: &Path,
    _device: &DiscoveredDevice,
    _progress: impl FnMut(&str),
) -> Result<bool, String> {
    Err("仅支持 Windows".to_string())
}
