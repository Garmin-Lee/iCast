// SPDX-License-Identifier: GPL-3.0-only
//! iCast Tauri 2 desktop shell.
//! Thin WebView2 UI wrapper over the headless `icast-core.exe` service.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod kernel_bridge;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use icast_protocol::SurfaceBounds;
use icast_updater::{
    launch_detached_updater, load_pending, maybe_launch_pending_on_startup, UpdatePaths,
};
use kernel_bridge::KernelBridge;
use serde::Serialize;
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent};
use tauri_plugin_dialog::DialogExt;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

const ALLOWED_METHODS: &[&str] = &[
    "hello",
    "devices.select",
    "devices.refresh",
    "session.start",
    "session.stop",
    "media.state",
    "media.stop",
    "audio.volume",
    "audio.output",
    "settings.update",
    "mode.select",
    "receiver.start",
    "receiver.stop",
    "usb.support",
    "diagnostics",
    "update.status",
    "update.check",
    "update.defer",
    "update.cancel",
];

#[derive(Serialize, Clone)]
struct WindowStatePayload {
    maximized: bool,
    fullscreen: bool,
    focused: bool,
}

#[derive(Serialize, Clone)]
struct AppInfoPayload {
    version: String,
    runtime: String,
}

struct ShellState {
    bridge: Arc<KernelBridge>,
    install_dir: PathBuf,
    quitting: Arc<AtomicBool>,
    restarts: Arc<AtomicU32>,
    surface_attached: Arc<AtomicBool>,
    last_bounds: Arc<Mutex<Option<SurfaceBounds>>>,
}

fn resolve_install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_kernel_dir(install_dir: &Path) -> PathBuf {
    if let Ok(override_dir) = std::env::var("ICAST_KERNEL_DIR") {
        let p = PathBuf::from(override_dir);
        if p.join("icast-core.exe").is_file() {
            return p;
        }
    }
    let packaged = install_dir.join("resources").join("kernel");
    if packaged.join("icast-core.exe").is_file() {
        return packaged;
    }
    // Dev mode: <workspace>/target/debug/iCast.exe -> <workspace>/build/kernel-out
    for ancestor in install_dir.ancestors() {
        let candidate = ancestor.join("build").join("kernel-out");
        if candidate.join("icast-core.exe").is_file() {
            return candidate;
        }
    }
    packaged
}

fn query_window_state(win: &WebviewWindow) -> WindowStatePayload {
    WindowStatePayload {
        maximized: win.is_maximized().unwrap_or(false),
        fullscreen: win.is_fullscreen().unwrap_or(false),
        focused: win.is_focused().unwrap_or(false),
    }
}

fn emit_window_state(win: &WebviewWindow) {
    let _ = win.emit("window:state", query_window_state(win));
}

#[cfg(windows)]
fn window_hwnd_string(win: &WebviewWindow) -> Option<String> {
    win.hwnd().ok().map(|h| (h.0 as isize).to_string())
}

#[cfg(not(windows))]
fn window_hwnd_string(_win: &WebviewWindow) -> Option<String> {
    None
}

#[cfg(windows)]
fn native_hwnd(win: &WebviewWindow) -> Option<windows::Win32::Foundation::HWND> {
    let raw = win.hwnd().ok()?;
    Some(windows::Win32::Foundation::HWND(
        raw.0 as *mut std::ffi::c_void,
    ))
}

#[cfg(windows)]
fn window_class_name(hwnd: windows::Win32::Foundation::HWND) -> String {
    use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

#[cfg(windows)]
fn apply_style_frame_changed(hwnd: windows::Win32::Foundation::HWND) {
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
    };
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

/// 在本进程内给主窗口补上 `WS_CLIPCHILDREN`，并给 WebView / 拖拽边框子窗口补上 `WS_CLIPSIBLINGS`。
#[cfg(windows)]
fn ensure_window_clip_styles(win: &WebviewWindow) {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindow, GetWindowLongPtrW, SetWindowLongPtrW, GWL_STYLE, GW_CHILD, GW_HWNDNEXT,
        WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
    };

    let Some(hwnd) = native_hwnd(win) else {
        return;
    };

    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let clip_children = WS_CLIPCHILDREN.0 as isize;
        if (style & clip_children) == 0 {
            let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, style | clip_children);
            apply_style_frame_changed(hwnd);
        }

        let Ok(mut child) = GetWindow(hwnd, GW_CHILD) else {
            return;
        };
        loop {
            if child.0.is_null() {
                break;
            }
            let class_name = window_class_name(child);
            if class_name == "WRY_WEBVIEW" || class_name == "TAURI_DRAG_RESIZE_BORDERS" {
                let child_style = GetWindowLongPtrW(child, GWL_STYLE);
                let clip_siblings = WS_CLIPSIBLINGS.0 as isize;
                if (child_style & clip_siblings) == 0 {
                    let _ = SetWindowLongPtrW(child, GWL_STYLE, child_style | clip_siblings);
                    apply_style_frame_changed(child);
                }
            }
            match GetWindow(child, GW_HWNDNEXT) {
                Ok(next) => child = next,
                Err(_) => break,
            }
        }
    }
}

#[cfg(not(windows))]
fn ensure_window_clip_styles(_win: &WebviewWindow) {}

fn attach_surface_for_window(state: &ShellState, app: &AppHandle) {
    let Some(win) = app.get_webview_window("main") else {
        return;
    };
    ensure_window_clip_styles(&win);
    let Some(hwnd) = window_hwnd_string(&win) else {
        return;
    };
    match state
        .bridge
        .invoke("surface.attach", json!({ "hwnd": hwnd }), Duration::from_secs(10))
    {
        Ok(_) => {
            state.surface_attached.store(true, Ordering::Release);
            if let Ok(guard) = state.last_bounds.lock() {
                if let Some(bounds) = *guard {
                    if let Ok(val) = serde_json::to_value(bounds) {
                        state.bridge.notify("surface.bounds", val);
                    }
                }
            }
        }
        Err(err) => {
            let _ = app.emit(
                "kernel:event",
                json!({
                    "event": "toast",
                    "data": { "level": "error", "text": format!("视频表面初始化失败：{err}") }
                }),
            );
        }
    }
}

fn boot_kernel(app: AppHandle) {
    let state = app.state::<ShellState>();
    state.surface_attached.store(false, Ordering::Release);

    let app_evt = app.clone();
    let app_exit = app.clone();
    let bridge = Arc::clone(&state.bridge);
    let quitting = Arc::clone(&state.quitting);
    let restarts = Arc::clone(&state.restarts);
    let attached = Arc::clone(&state.surface_attached);

    match bridge.start(
        move |event, data| {
            let _ = app_evt.emit("kernel:event", json!({ "event": event, "data": data }));
        },
        move |code, expected| {
            attached.store(false, Ordering::Release);
            let _ = app_exit.emit("kernel:status", json!({ "running": false, "code": code }));
            if expected || quitting.load(Ordering::Acquire) {
                return;
            }
            let count = restarts.fetch_add(1, Ordering::Relaxed);
            if count < 3 {
                let _ = app_exit.emit(
                    "kernel:event",
                    json!({
                        "event": "toast",
                        "data": { "level": "warning", "text": "投屏服务意外退出，正在自动重启…" }
                    }),
                );
                let retry_app = app_exit.clone();
                let retry_quitting = Arc::clone(&quitting);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(800));
                    if !retry_quitting.load(Ordering::Acquire) {
                        boot_kernel(retry_app);
                    }
                });
            }
        },
    ) {
        Ok(pid) => {
            let _ = app.emit("kernel:status", json!({ "running": true, "pid": pid }));
            let attach_app = app.clone();
            std::thread::spawn(move || {
                let st = attach_app.state::<ShellState>();
                attach_surface_for_window(&st, &attach_app);
                let _ = attach_app.emit("kernel:ready", json!({ "pid": pid }));
            });
        }
        Err(err) => {
            let _ = app.emit(
                "kernel:event",
                json!({
                    "event": "toast",
                    "data": { "level": "error", "text": format!("无法启动投屏服务：{err}") }
                }),
            );
        }
    }
}

#[tauri::command]
async fn kernel_invoke(
    state: State<'_, ShellState>,
    method: String,
    params: Option<Value>,
) -> Result<Value, String> {
    if !ALLOWED_METHODS.contains(&method.as_str()) {
        return Err(format!("不允许的服务调用：{method}"));
    }
    let bridge = Arc::clone(&state.bridge);
    let timeout = if method == "session.start" || method == "devices.select" || method == "mode.select" {
        Duration::from_secs(320)
    } else {
        Duration::from_secs(30)
    };
    let payload = params.unwrap_or_else(|| json!({}));
    tauri::async_runtime::spawn_blocking(move || bridge.invoke(&method, payload, timeout))
        .await
        .map_err(|e| format!("调度服务调用失败：{e}"))?
}

#[tauri::command]
fn set_surface_bounds(state: State<'_, ShellState>, bounds: SurfaceBounds) {
    let clean = SurfaceBounds {
        x: bounds.x,
        y: bounds.y,
        width: bounds.width.max(1),
        height: bounds.height.max(1),
        radius: bounds.radius.max(0),
        visible: bounds.visible,
    };
    if let Ok(mut guard) = state.last_bounds.lock() {
        *guard = Some(clean);
    }
    if state.surface_attached.load(Ordering::Acquire) {
        if let Ok(val) = serde_json::to_value(clean) {
            state.bridge.notify("surface.bounds", val);
        }
    }
}

#[tauri::command]
fn window_control(win: WebviewWindow, action: String) -> WindowStatePayload {
    match action.as_str() {
        "minimize" => {
            let _ = win.minimize();
        }
        "maximize" => {
            if !win.is_fullscreen().unwrap_or(false) {
                if win.is_maximized().unwrap_or(false) {
                    let _ = win.unmaximize();
                } else {
                    let _ = win.maximize();
                }
            }
        }
        "fullscreen" => {
            let next = !win.is_fullscreen().unwrap_or(false);
            let _ = win.set_fullscreen(next);
        }
        "exit-fullscreen" => {
            if win.is_fullscreen().unwrap_or(false) {
                let _ = win.set_fullscreen(false);
            }
        }
        "close" => {
            let _ = win.close();
        }
        _ => {}
    }
    let st = query_window_state(&win);
    let _ = win.emit("window:state", st.clone());
    st
}

#[tauri::command]
fn window_state(win: WebviewWindow) -> WindowStatePayload {
    query_window_state(&win)
}

#[tauri::command]
fn app_info() -> AppInfoPayload {
    AppInfoPayload {
        version: APP_VERSION.to_string(),
        runtime: "Tauri 2 / WebView2".to_string(),
    }
}

fn reveal_in_explorer(path: &Path) {
    #[cfg(windows)]
    {
        let arg = format!("/select,\"{}\"", path.display());
        let _ = Command::new("explorer.exe").arg(arg).spawn();
    }
}

#[tauri::command]
fn open_notices(state: State<'_, ShellState>) -> Result<(), String> {
    let candidates = [
        state.install_dir.join("NOTICE.md"),
        state
            .install_dir
            .parent()
            .and_then(Path::parent)
            .map(|p| p.join("NOTICE.md"))
            .unwrap_or_default(),
    ];
    for path in candidates {
        if path.is_file() {
            reveal_in_explorer(&path);
            return Ok(());
        }
    }
    Err("未找到 NOTICE.md 文件。".to_string())
}

#[tauri::command]
fn shell_reveal(file: String) {
    let path = PathBuf::from(&file);
    if file.to_ascii_lowercase().ends_with(".png") && path.is_file() {
        reveal_in_explorer(&path);
    }
}

#[tauri::command]
async fn session_screenshot(
    app: AppHandle,
    state: State<'_, ShellState>,
) -> Result<Option<String>, String> {
    if !state.bridge.is_running() {
        return Err("投屏服务未运行".to_string());
    }
    let stamp = chrono_like_timestamp();
    let default_name = format!("iPhone-{stamp}.png");
    let pictures = app.path().picture_dir().ok();

    let (tx, rx) = std::sync::mpsc::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_title("保存原始尺寸截图")
        .set_file_name(&default_name)
        .add_filter("PNG 图片", &["png"]);
    if let Some(dir) = pictures {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file(move |picked| {
        let _ = tx.send(picked);
    });

    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| format!("打开保存对话框失败：{e}"))?;

    let Some(file_path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let path_str = file_path.to_string_lossy().to_string();
    let bridge = Arc::clone(&state.bridge);
    let saved = tauri::async_runtime::spawn_blocking(move || {
        bridge.invoke(
            "session.screenshot",
            json!({ "path": path_str }),
            Duration::from_secs(60),
        )
    })
    .await
    .map_err(|e| format!("截图任务异常：{e}"))??;
    Ok(saved.as_str().map(str::to_string))
}

fn decode_base64_standard(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity((input.len() / 4) * 3);
    let mut buf = [0u8; 4];
    let mut count = 0usize;
    let mut pad = 0usize;
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pad += 1;
                0
            }
            _ => return Err("截图数据格式无效。".to_string()),
        };
        buf[count] = val;
        count += 1;
        if count == 4 {
            out.push((buf[0] << 2) | (buf[1] >> 4));
            if pad < 2 {
                out.push((buf[1] << 4) | (buf[2] >> 2));
            }
            if pad == 0 {
                out.push((buf[2] << 6) | buf[3]);
            }
            count = 0;
            pad = 0;
        }
    }
    if count != 0 {
        return Err("截图数据长度无效。".to_string());
    }
    Ok(out)
}

#[tauri::command]
async fn save_media_screenshot(app: AppHandle, data_url: String) -> Result<Option<String>, String> {
    const PREFIX: &str = "data:image/png;base64,";
    const MAX_PNG_BYTES: usize = 32 * 1024 * 1024;
    let b64 = data_url
        .strip_prefix(PREFIX)
        .ok_or_else(|| "仅支持保存 PNG 格式截图。".to_string())?;
    let bytes = decode_base64_standard(b64)?;
    if bytes.len() < 8
        || bytes.len() > MAX_PNG_BYTES
        || &bytes[..8] != b"\x89PNG\r\n\x1a\n"
    {
        return Err("截图 PNG 数据无效。".to_string());
    }
    let stamp = chrono_like_timestamp();
    let default_name = format!("iCast-{stamp}.png");
    let pictures = app.path().picture_dir().ok();

    let (tx, rx) = std::sync::mpsc::channel();
    let mut dialog = app
        .dialog()
        .file()
        .set_title("保存视频截图")
        .set_file_name(&default_name)
        .add_filter("PNG 图片", &["png"]);
    if let Some(dir) = pictures {
        dialog = dialog.set_directory(dir);
    }
    dialog.save_file(move |picked| {
        let _ = tx.send(picked);
    });

    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv().ok().flatten())
        .await
        .map_err(|e| format!("打开保存对话框失败：{e}"))?;

    let Some(file_path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    std::fs::write(&file_path, &bytes).map_err(|e| format!("写入截图失败：{e}"))?;
    Ok(Some(file_path.to_string_lossy().to_string()))
}

#[tauri::command]
fn update_restart_now(app: AppHandle, state: State<'_, ShellState>) -> Result<(), String> {
    let paths = UpdatePaths::default_user_paths();
    let pending = load_pending(&paths).ok_or_else(|| "当前没有已就绪的更新包。".to_string())?;
    state.quitting.store(true, Ordering::Release);
    if let Some(win) = app.get_webview_window("main") {
        let _ = win.hide();
    }
    let bridge = Arc::clone(&state.bridge);
    std::thread::spawn(move || {
        bridge.shutdown();
        if let Err(err) = launch_detached_updater(&paths, &pending, true) {
            let _ = std::fs::write(
                paths.root.join("launch-error.txt"),
                format!("launch_updater_failed: {err}\r\n"),
            );
        }
        app.exit(0);
    });
    Ok(())
}

fn chrono_like_timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn main() {
    let install_dir = resolve_install_dir();
    let update_paths = UpdatePaths::default_user_paths();

    // Apply any staged update chosen for "next restart" before loading WebView2 or DLLs.
    if let Ok(true) = maybe_launch_pending_on_startup(&update_paths, &install_dir, APP_VERSION) {
        return;
    }

    let kernel_dir = resolve_kernel_dir(&install_dir);
    let bridge = Arc::new(KernelBridge::new(kernel_dir));

    let shell_state = ShellState {
        bridge,
        install_dir,
        quitting: Arc::new(AtomicBool::new(false)),
        restarts: Arc::new(AtomicU32::new(0)),
        surface_attached: Arc::new(AtomicBool::new(false)),
        last_bounds: Arc::new(Mutex::new(None)),
    };

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.unminimize();
                let _ = win.show();
                let _ = win.set_focus();
            }
        }))
        .manage(shell_state)
        .invoke_handler(tauri::generate_handler![
            kernel_invoke,
            set_surface_bounds,
            window_control,
            window_state,
            app_info,
            open_notices,
            shell_reveal,
            session_screenshot,
            save_media_screenshot,
            update_restart_now,
        ])
        .setup(|app| {
            let handle = app.handle().clone();
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.show();
                ensure_window_clip_styles(&win);
                let win_ref = win.clone();
                let handle_close = handle.clone();
                let handle_focus = handle.clone();
                win.on_window_event(move |event| match event {
                    WindowEvent::Resized(_) => {
                        emit_window_state(&win_ref);
                    }
                    WindowEvent::Focused(focused) => {
                        emit_window_state(&win_ref);
                        if *focused {
                            let st = handle_focus.state::<ShellState>();
                            let visible = st
                                .last_bounds
                                .lock()
                                .ok()
                                .and_then(|guard| *guard)
                                .map(|bounds| bounds.visible)
                                .unwrap_or(false);
                            if st.surface_attached.load(Ordering::Acquire) && visible {
                                let bridge = Arc::clone(&st.bridge);
                                std::thread::spawn(move || {
                                    bridge.notify("surface.raise", json!({}));
                                });
                            }
                        }
                    }
                    WindowEvent::CloseRequested { api, .. } => {
                        let st = handle_close.state::<ShellState>();
                        if st.quitting.swap(true, Ordering::AcqRel) {
                            return;
                        }
                        api.prevent_close();
                        let started = Instant::now();
                        let _ = win_ref.hide();
                        let bridge = Arc::clone(&st.bridge);
                        let exit_handle = handle_close.clone();
                        std::thread::spawn(move || {
                            bridge.shutdown();
                            let log_dir = bridge.kernel_dir().join("logs");
                            if log_dir.is_dir() {
                                let _ = std::fs::write(
                                    log_dir.join("ui-close-timing.txt"),
                                    format!("UI close total ms={}\r\n", started.elapsed().as_millis()),
                                );
                            }
                            exit_handle.exit(0);
                        });
                    }
                    _ => {}
                });
            }
            boot_kernel(handle);
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running iCast");
}
