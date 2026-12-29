// SPDX-License-Identifier: GPL-3.0-only
//! Short-lived detached worker binary (`icast-recovery.exe`) serving two
//! independent out-of-process operations:
//! 1. `--restore-usb` / `--probe-handoff`: Two-phase Ready/Go USB configuration
//!    recovery after mirroring stops or the UI process exits.
//! 2. `--apply-update`: Lock-free transactional directory replacement and
//!    relaunch after a verified GitHub Release update has been staged.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = if args.first().map(String::as_str) == Some("--apply-update") {
        run_apply_update(&args[1..])
    } else {
        win_usb::run_usb_recovery(&args)
    };
    std::process::exit(code);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("icast-recovery is Windows-only");
    std::process::exit(1);
}

fn run_apply_update(args: &[String]) -> i32 {
    if args.len() < 4 {
        return 31;
    }
    let parent_pid: u32 = args[0].parse().unwrap_or(0);
    let install_dir = PathBuf::from(&args[1]);
    let payload_dir = PathBuf::from(&args[2]);
    let pending_file = PathBuf::from(&args[3]);
    let relaunch_exe = args.get(4).cloned().unwrap_or_default();

    #[cfg(windows)]
    if parent_pid != 0 {
        win_usb::wait_for_process_exit(parent_pid, 15_000);
    }
    // Brief grace window so Windows releases all file handles on child processes.
    thread::sleep(Duration::from_millis(250));

    let mut applied = false;
    let mut last_error = String::new();
    for attempt in 0..8 {
        match icast_updater::apply::apply_payload_transaction(&install_dir, &payload_dir) {
            Ok(()) => {
                applied = true;
                break;
            }
            Err(err) => {
                last_error = err.to_string();
                if attempt < 7 {
                    thread::sleep(Duration::from_millis(350));
                }
            }
        }
    }

    if applied {
        if let Ok(text) = fs::read_to_string(&pending_file) {
            if let Ok(pending) = serde_json::from_str::<icast_updater::PendingUpdate>(&text) {
                icast_updater::apply::cleanup_after_apply(&pending_file, &pending);
            }
        }
    } else {
        let log_path = pending_file
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join("last-apply-error.txt");
        let _ = fs::write(log_path, format!("apply_failed: {last_error}\r\n"));
    }

    if !relaunch_exe.is_empty() && Path::new(&relaunch_exe).is_file() {
        let mut cmd = Command::new(&relaunch_exe);
        if let Some(dir) = Path::new(&relaunch_exe).parent() {
            cmd.current_dir(dir);
        }
        let _ = cmd.spawn();
    }

    if applied { 0 } else { 32 }
}

#[cfg(windows)]
mod win_usb {
    use super::*;
    use libloading::{Library, Symbol};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0,
    };
    use windows::Win32::System::LibraryLoader::{
        SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, OpenProcess, ReleaseMutex, SetEvent,
        WaitForSingleObject, EVENT_MODIFY_STATE, PROCESS_SYNCHRONIZE, SYNCHRONIZATION_SYNCHRONIZE,
    };

    const ACTIVE_EVENT: &str = r"Local\iCast.UsbRecovery.Active.v1";
    const CONTROLS_MUTEX: &str = r"Local\iCast.UsbRecovery.Controls.v1";

    struct OwnedHandle(HANDLE);
    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            if !self.0.is_invalid() {
                unsafe {
                    let _ = CloseHandle(self.0);
                }
            }
        }
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn wait_for_process_exit(pid: u32, timeout_ms: u32) {
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
                let owned = OwnedHandle(handle);
                let _ = WaitForSingleObject(owned.0, timeout_ms);
            }
        }
    }

    fn write_result(logs: &Path, id: &str, state: &str, elapsed_ms: u128, message: &str) {
        let text = format!(
            "Result={state}\r\nElapsed ms={elapsed_ms}\r\nWorker PID={}\r\n{message}",
            std::process::id()
        );
        let _ = fs::write(logs.join(format!("recovery-{id}.result.txt")), text);
    }

    fn normalize_serial(raw: &str) -> Option<String> {
        let clean: String = raw
            .chars()
            .filter(|c| *c != '-')
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if (8..=40).contains(&clean.len()) && clean.bytes().all(|b| b.is_ascii_alphanumeric()) {
            Some(clean)
        } else {
            None
        }
    }

    fn normalize_guid_token(raw: &str) -> Option<String> {
        let clean: String = raw
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .map(|c| c.to_ascii_lowercase())
            .collect();
        if clean.len() == 32 {
            Some(clean)
        } else {
            None
        }
    }

    pub fn run_usb_recovery(args: &[String]) -> i32 {
        if args.len() != 5 {
            return 21;
        }
        let mode = args[0].as_str();
        if mode != "--restore-usb" && mode != "--probe-handoff" {
            return 21;
        }
        let Some(serial_clean) = normalize_serial(&args[1]) else {
            return 22;
        };
        let Ok(configuration) = args[2].parse::<u32>() else {
            return 22;
        };
        if configuration == 0 || configuration > 255 {
            return 22;
        }
        let topology = &args[3];
        if topology.is_empty() || topology.len() > 1024 {
            return 22;
        }
        let Some(token_id) = normalize_guid_token(&args[4]) else {
            return 22;
        };

        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."));
        let logs = exe_dir.join("logs");
        let _ = fs::create_dir_all(&logs);

        let started = Instant::now();
        let mut committed = false;

        let outcome: std::result::Result<i32, String> = (|| {
            unsafe {
                let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
            }
            std::env::set_var(
                "IPHONE_MIRROR_LOG_FILE",
                logs.join(format!("recovery-{token_id}.log")),
            );

            let device_event_name = wide_nul(&format!(r"Local\iCast.UsbRecovery.Device.{serial_clean}"));
            let active_event_name = wide_nul(ACTIVE_EVENT);
            let ready_name = wide_nul(&format!(r"Local\iCast.UsbRecovery.Handoff.{}.Ready", args[4]));
            let go_name = wide_nul(&format!(r"Local\iCast.UsbRecovery.Handoff.{}.Go", args[4]));

            let (device_handle, first_owner) = unsafe {
                let h = CreateEventW(None, true, false, PCWSTR(device_event_name.as_ptr()))
                    .map_err(|e| format!("CreateEvent(device) failed: {e}"))?;
                let existed = GetLastError() == ERROR_ALREADY_EXISTS;
                (OwnedHandle(h), !existed)
            };
            let _active_handle = unsafe {
                let h = CreateEventW(None, true, false, PCWSTR(active_event_name.as_ptr()))
                    .map_err(|e| format!("CreateEvent(active) failed: {e}"))?;
                OwnedHandle(h)
            };
            let ready_handle = unsafe {
                let h = OpenEventW(EVENT_MODIFY_STATE, false, PCWSTR(ready_name.as_ptr()))
                    .map_err(|e| format!("OpenEvent(ready) failed: {e}"))?;
                OwnedHandle(h)
            };
            let go_handle = unsafe {
                let h = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, PCWSTR(go_name.as_ptr()))
                    .map_err(|e| format!("OpenEvent(go) failed: {e}"))?;
                OwnedHandle(h)
            };

            let core_lib = if mode == "--restore-usb" {
                let dll_path = exe_dir.join("iPhoneMirror.Core.dll");
                let lib = unsafe { Library::new(OsStr::new(&dll_path)) }
                    .map_err(|e| format!("Failed to load iPhoneMirror.Core.dll: {e}"))?;
                let init_rc = unsafe {
                    let sym: Symbol<unsafe extern "C" fn() -> i32> = lib
                        .get(b"im_initialize\0")
                        .map_err(|e| format!("Missing im_initialize: {e}"))?;
                    sym()
                };
                if init_rc != 0 {
                    return Err(format!("Recovery core initialization failed ({init_rc})"));
                }
                Some(lib)
            } else {
                None
            };

            // Signal ready only after all dependencies are loaded.
            unsafe {
                SetEvent(ready_handle.0).map_err(|e| format!("SetEvent(ready) failed: {e}"))?;
            }
            let wait_go = unsafe { WaitForSingleObject(go_handle.0, 5_000) };
            if wait_go != WAIT_OBJECT_0 {
                if let Some(lib) = core_lib {
                    shutdown_core(&lib);
                }
                write_result(
                    &logs,
                    &token_id,
                    "CANCELLED",
                    started.elapsed().as_millis(),
                    "No commit; USB untouched.\r\n",
                );
                return Ok(23);
            }
            committed = true;

            if !first_owner {
                if let Some(lib) = core_lib {
                    shutdown_core(&lib);
                }
                write_result(
                    &logs,
                    &token_id,
                    "ALREADY_QUEUED",
                    started.elapsed().as_millis(),
                    "Existing worker owns this device.\r\n",
                );
                return Ok(0);
            }

            let mutex_name = wide_nul(CONTROLS_MUTEX);
            let gate = unsafe {
                let h = CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr()))
                    .map_err(|e| format!("CreateMutex failed: {e}"))?;
                OwnedHandle(h)
            };
            let wait_gate = unsafe { WaitForSingleObject(gate.0, 35_000) };
            if wait_gate != WAIT_OBJECT_0 && wait_gate != WAIT_ABANDONED {
                if let Some(lib) = core_lib {
                    shutdown_core(&lib);
                }
                return Err("USB recovery queue timed out.".to_string());
            }

            let (rc, err_msg) = if mode == "--probe-handoff" {
                thread::sleep(Duration::from_millis(1800));
                (0i32, String::new())
            } else if let Some(ref lib) = core_lib {
                let serial_w = wide_nul(&args[1]);
                let topo_w = wide_nul(topology);
                let rc = unsafe {
                    let restore: Symbol<
                        unsafe extern "C" fn(*const u16, u32, *const u16) -> i32,
                    > = lib
                        .get(b"nm_restore_usb_configuration\0")
                        .map_err(|e| format!("Missing nm_restore_usb_configuration: {e}"))?;
                    restore(serial_w.as_ptr(), configuration, topo_w.as_ptr())
                };
                let msg = if rc == 0 {
                    String::new()
                } else {
                    last_core_error(lib)
                };
                (rc, msg)
            } else {
                (-1, "Missing core library".to_string())
            };

            unsafe {
                let _ = ReleaseMutex(gate.0);
            }
            if let Some(lib) = core_lib {
                shutdown_core(&lib);
            }
            drop(device_handle);

            write_result(
                &logs,
                &token_id,
                if rc == 0 { "OK" } else { "FAILED" },
                started.elapsed().as_millis(),
                &format!("Error={err_msg}\r\n"),
            );
            Ok(if rc == 0 { 0 } else { 1 })
        })();

        match outcome {
            Ok(code) => code,
            Err(err) => {
                write_result(
                    &logs,
                    &token_id,
                    if committed { "FAILED" } else { "REJECTED" },
                    started.elapsed().as_millis(),
                    &format!("{err}\r\n"),
                );
                1
            }
        }
    }

    fn shutdown_core(lib: &Library) {
        unsafe {
            if let Ok(sym) = lib.get::<unsafe extern "C" fn()>(b"im_shutdown\0") {
                sym();
            }
        }
    }

    fn last_core_error(lib: &Library) -> String {
        unsafe {
            let Ok(sym) = lib.get::<unsafe extern "C" fn() -> *const u16>(b"im_last_error\0") else {
                return String::new();
            };
            let ptr = sym();
            if ptr.is_null() {
                return String::new();
            }
            let mut len = 0usize;
            while *ptr.add(len) != 0 && len < 1024 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }
}
