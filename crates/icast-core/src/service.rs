// SPDX-License-Identifier: GPL-3.0-only
//! Event-driven headless session service & stdio JSON-RPC server.

use std::collections::HashSet;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use icast_audio::{AudioBufferingMode, AudioPacketHeader, PacketFetch, SharedAudioPlayer};
use icast_protocol::{
    AirPlayProfile, AppSettings, ConnectionMode, DevicesEvent, HelloResult, KernelStateEvent,
    MediaCastEvent, RpcMessage, RpcRequest, StreamStatsEvent, SurfaceBounds, ToastEvent,
    UpdateStage, UpdateStatus,
};
use icast_updater::{
    clear_pending, load_pending, set_apply_on_restart, status_from_pending, UpdatePaths,
    WinHttpTransport,
};
use serde_json::{json, Value};

use crate::airplay;
use crate::driver;
use crate::media_proxy::MediaProxy;
use crate::native_abi::{
    is_native_resolution, verify_abi_sizes, CaptureOptions, DiscoveredDevice, EnvironmentInfo,
    MediaCastCommandKind, NativeCore, API_VERSION, MEDIA_CAST_FLAG_MUTED,
    MEDIA_CAST_FLAG_MUTE_SPECIFIED, RESULT_BACKEND_UNAVAILABLE, RESULT_BUFFER_TOO_SMALL, RESULT_OK,
};
use crate::recovery;
use crate::screenshot;
use crate::stall::{StallAction, WirelessStallTracker};
use crate::surface::VideoSurface;

pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone)]
struct RpcWriter {
    inner: Arc<Mutex<Box<dyn Write + Send>>>,
}

impl RpcWriter {
    fn new(writer: Box<dyn Write + Send>) -> Self {
        Self {
            inner: Arc::new(Mutex::new(writer)),
        }
    }

    fn send(&self, msg: &RpcMessage) {
        if let Ok(line) = serde_json::to_string(msg) {
            if let Ok(mut guard) = self.inner.lock() {
                let _ = writeln!(guard, "{line}");
                let _ = guard.flush();
            }
        }
    }

    fn reply_ok(&self, id: u64, result: Value) {
        if id != 0 {
            self.send(&RpcMessage::ok(id, result));
        }
    }

    fn reply_err(&self, id: u64, err: impl Into<String>) {
        if id != 0 {
            self.send(&RpcMessage::err(id, err));
        }
    }

    fn emit(&self, name: &str, data: Value) {
        self.send(&RpcMessage::event(name, data));
    }
}

enum CoreMsg {
    Request(RpcRequest),
    Tick,
    Disconnected,
    InitDone(Result<Arc<NativeCore>, String>),
    RefreshDone(Result<(EnvironmentInfo, Vec<DiscoveredDevice>, bool), String>),
    DriverPrepDone {
        udid: String,
        result: Result<String, String>,
    },
    ReceiverStarted {
        rpc_id: u64,
        generation: u64,
        result: Result<(), String>,
    },
    SessionStarted {
        rpc_id: u64,
        wireless: bool,
        device: DiscoveredDevice,
        result: Result<u64, String>,
    },
    StopFinished {
        rpc_ids: Vec<u64>,
        wireless: bool,
        stop_receiver: bool,
        elapsed_ms: u128,
        warning: Option<String>,
    },
    UpdateProgress(UpdateStatus),
}

pub struct CoreConfig {
    pub kernel_dir: PathBuf,
    pub install_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl CoreConfig {
    pub fn from_kernel_dir(kernel_dir: PathBuf) -> Self {
        let logs_dir = kernel_dir.join("logs");
        // In packaged layout: <install_dir>/resources/kernel/icast-core.exe
        let install_dir = kernel_dir
            .parent()
            .and_then(|p| {
                if p.file_name()
                    .and_then(|s| s.to_str())
                    .map(|s| s.eq_ignore_ascii_case("resources"))
                    .unwrap_or(false)
                {
                    p.parent().map(Path::to_path_buf)
                } else {
                    None
                }
            })
            .unwrap_or_else(|| kernel_dir.clone());
        Self {
            kernel_dir,
            install_dir,
            logs_dir,
        }
    }
}

pub fn run_self_test(kernel_dir: &Path) -> Result<String, String> {
    let logs = kernel_dir.join("logs");
    let _ = fs::create_dir_all(&logs);
    std::env::set_var("IPHONE_MIRROR_LOG_FILE", logs.join("protocol.log"));

    let mut report = String::new();
    let result: Result<(), String> = (|| {
        for line in verify_abi_sizes().map_err(|e| e.to_string())? {
            report.push_str(&line);
            report.push_str("\r\n");
        }
        let core = NativeCore::load(kernel_dir).map_err(|e| e.to_string())?;
        core.initialize().map_err(|e| e.to_string())?;
        let check = (|| {
            let (running, ready) = core.wireless_receiver_status().map_err(|e| e.to_string())?;
            let devices = core.devices(true).map_err(|e| e.to_string())?;
            if running || ready || !devices.is_empty() {
                return Err("Unexpected idle wireless receiver state".to_string());
            }
            airplay::check_runtime(kernel_dir)?;
            report.push_str("AirPlay runtime / idle receiver: PASS\r\n");
            Ok(())
        })();
        core.shutdown();
        check?;
        report.push_str(&format!(
            "Native ABI {API_VERSION} load / initialize / shutdown: PASS\r\n"
        ));
        let json = serde_json::to_string(&json!({"ok": true})).map_err(|e| e.to_string())?;
        if json != r#"{"ok":true}"# {
            return Err("JSON channel mismatch".to_string());
        }
        report.push_str("JSON channel: PASS\r\n");
        Ok(())
    })();

    let out_text = match &result {
        Ok(()) => report.clone(),
        Err(err) => format!("{report}FAIL: {err}\r\n"),
    };
    let _ = fs::write(logs.join("kernel-self-test.txt"), &out_text);
    result.map(|()| out_text)
}

pub fn build_diagnostics_report(kernel_dir: &Path) -> Result<String, String> {
    let core = NativeCore::load(kernel_dir).map_err(|e| e.to_string())?;
    core.initialize().map_err(|e| e.to_string())?;
    let env = core.environment().map_err(|e| e.to_string());
    let devs = core.devices(false).map_err(|e| e.to_string());
    core.shutdown();
    let env = env?;
    let devs = devs?;
    Ok(format_diagnostics(&env, devs.len()))
}

fn format_diagnostics(env: &EnvironmentInfo, wired_count: usize) -> String {
    format!(
        "iCast Core {APP_VERSION} / Windows x64 / QuickTime USB + AirPlay / ABI {API_VERSION}\r\n\
         Apple service installed/running: {}/{}\r\n\
         USBMux 27015 available: {}\r\n\
         Physical Apple USB devices: {}\r\n\
         libusb runtime available: {}\r\n\
         Apple INF present: {}\r\n\
         Connected wired devices: {}\r\n",
        env.service_installed,
        env.service_running,
        env.standard_mux,
        env.apple_usb_devices,
        env.libusb_runtime,
        driver::has_apple_driver(),
        wired_count
    )
}

pub fn list_usb_devices_once(
    kernel_dir: &Path,
) -> Result<Vec<icast_protocol::DeviceSummary>, String> {
    let core = NativeCore::load(kernel_dir).map_err(|e| e.to_string())?;
    core.initialize().map_err(|e| e.to_string())?;
    let res = core
        .devices(false)
        .map(|list| list.into_iter().map(|d| d.to_summary()).collect())
        .map_err(|e| e.to_string());
    core.shutdown();
    res
}

#[cfg(windows)]
fn isolate_stdio_channel() -> (Box<dyn io::Read + Send>, Box<dyn Write + Send>) {
    use std::fs::File;
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows::Win32::System::Console::{
        GetStdHandle, SetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    unsafe {
        let proc = GetCurrentProcess();
        let raw_in = GetStdHandle(STD_INPUT_HANDLE).unwrap_or(INVALID_HANDLE_VALUE);
        let raw_out = GetStdHandle(STD_OUTPUT_HANDLE).unwrap_or(INVALID_HANDLE_VALUE);
        let mut dup_in = HANDLE::default();
        let mut dup_out = HANDLE::default();
        let in_ok = DuplicateHandle(proc, raw_in, proc, &mut dup_in, 0, false, DUPLICATE_SAME_ACCESS).is_ok();
        let out_ok = DuplicateHandle(proc, raw_out, proc, &mut dup_out, 0, false, DUPLICATE_SAME_ACCESS).is_ok();

        let nul: Vec<u16> = "NUL".encode_utf16().chain(std::iter::once(0)).collect();
        if let Ok(nul_h) = CreateFileW(
            PCWSTR(nul.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            Default::default(),
            None,
        ) {
            let _ = SetStdHandle(STD_OUTPUT_HANDLE, nul_h);
            let _ = SetStdHandle(STD_ERROR_HANDLE, nul_h);
        }

        if in_ok && out_ok {
            let reader = File::from_raw_handle(dup_in.0 as RawHandle);
            let writer = File::from_raw_handle(dup_out.0 as RawHandle);
            return (Box::new(reader), Box::new(writer));
        }
    }
    (Box::new(io::stdin()), Box::new(io::stdout()))
}

#[cfg(not(windows))]
fn isolate_stdio_channel() -> (Box<dyn io::Read + Send>, Box<dyn Write + Send>) {
    (Box::new(io::stdin()), Box::new(io::stdout()))
}

pub fn run_stdio_server(config: CoreConfig) -> Result<(), String> {
    let _ = fs::create_dir_all(&config.logs_dir);
    let _ = std::env::set_current_dir(&config.kernel_dir);
    std::env::set_var(
        "IPHONE_MIRROR_LOG_FILE",
        config.logs_dir.join("protocol.log"),
    );

    #[cfg(windows)]
    unsafe {
        use windows::Win32::System::LibraryLoader::{
            SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_DEFAULT_DIRS,
        };
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
    }

    let (reader, writer) = isolate_stdio_channel();
    let rpc = RpcWriter::new(writer);
    let surface = VideoSurface::new()?;

    let (tx, rx) = mpsc::channel::<CoreMsg>();

    // Stdio JSON-RPC reader thread
    let read_tx = tx.clone();
    thread::Builder::new()
        .name("icast-ipc-reader".to_string())
        .spawn(move || {
            let buf = BufReader::new(reader);
            for line in buf.lines() {
                let Ok(line) = line else { break };
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                if let Ok(req) = serde_json::from_str::<RpcRequest>(trimmed) {
                    if read_tx.send(CoreMsg::Request(req)).is_err() {
                        break;
                    }
                }
            }
            let _ = read_tx.send(CoreMsg::Disconnected);
        })
        .map_err(|e| format!("无法启动 IPC 读取线程：{e}"))?;

    // 150ms service ticker (keeps media-cast commands responsive while stats/USB keep their own cadence)
    let tick_tx = tx.clone();
    let stop_ticker = Arc::new(AtomicBool::new(false));
    let ticker_flag = Arc::clone(&stop_ticker);
    thread::Builder::new()
        .name("icast-ticker".to_string())
        .spawn(move || {
            while !ticker_flag.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(150));
                if ticker_flag.load(Ordering::Relaxed) {
                    break;
                }
                if tick_tx.send(CoreMsg::Tick).is_err() {
                    break;
                }
            }
        })
        .map_err(|e| format!("无法启动定时器线程：{e}"))?;

    let mut engine = CoreEngine::new(config, rpc, surface, tx);
    engine.run(rx);

    stop_ticker.store(true, Ordering::Relaxed);
    Ok(())
}

struct CoreEngine {
    config: CoreConfig,
    settings_path: PathBuf,
    rpc: RpcWriter,
    surface: VideoSurface,
    tx: mpsc::Sender<CoreMsg>,

    core: Option<Arc<NativeCore>>,
    settings: AppSettings,
    usb_devices: Vec<DiscoveredDevice>,
    wireless_devices: Vec<DiscoveredDevice>,
    devices: Vec<DiscoveredDevice>,
    selected_udid: Option<String>,
    active: Option<DiscoveredDevice>,
    active_wireless: bool,
    prepared_devices: HashSet<String>,

    initialized: bool,
    init_abort: Arc<AtomicBool>,
    closing_flag: Arc<AtomicBool>,
    busy: bool,
    usb_refreshing: bool,
    closing: bool,
    recovering: bool,
    stopping: bool,
    pending_stop_rpcs: Vec<u64>,
    pending_switch: Option<(String, u64)>,

    session: u64,
    audio: Option<SharedAudioPlayer>,
    media_proxy: Option<MediaProxy>,
    media_active: bool,
    media_command_id: u64,
    media_label: Option<String>,
    receiver: bool,
    receiver_starting: bool,
    receiver_restart_pending: bool,
    receiver_generation: u64,
    receiver_auto_disabled: bool,
    receiver_retry_at: Option<Instant>,
    receiver_retry_count: u32,
    receiver_error: Option<String>,
    ready: bool,
    needs_support: bool,
    receiver_deadline: Option<Instant>,
    next_discovery: Instant,
    last_stats_poll: Instant,
    last_wireless_poll: Instant,
    recovery_started: SystemTime,

    phase: String,
    message: String,
    driver_status: String,

    update_paths: UpdatePaths,
    update_status: UpdateStatus,
    update_busy: bool,
    update_cancel: Arc<AtomicBool>,
    auto_update_triggered: bool,
    startup_instant: Instant,
    wireless_stall: WirelessStallTracker,
}

impl CoreEngine {
    fn new(
        config: CoreConfig,
        rpc: RpcWriter,
        surface: VideoSurface,
        tx: mpsc::Sender<CoreMsg>,
    ) -> Self {
        let settings_path = config.kernel_dir.join("settings.json");
        let mut settings = load_settings(&settings_path);
        if settings.update_repo.trim().is_empty() {
            if let Ok(env_repo) = std::env::var("ICAST_UPDATE_REPO") {
                if !env_repo.trim().is_empty() {
                    settings.update_repo = env_repo.trim().to_string();
                }
            }
        }
        let update_paths = UpdatePaths::default_user_paths();
        let update_status = if let Some(pending) = load_pending(&update_paths) {
            status_from_pending(APP_VERSION, &settings.update_repo, &pending)
        } else {
            UpdateStatus::idle(APP_VERSION, &settings.update_repo)
        };

        Self {
            config,
            settings_path,
            rpc,
            surface,
            tx,
            core: None,
            settings,
            usb_devices: Vec::new(),
            wireless_devices: Vec::new(),
            devices: Vec::new(),
            selected_udid: None,
            active: None,
            active_wireless: false,
            prepared_devices: HashSet::new(),
            initialized: false,
            init_abort: Arc::new(AtomicBool::new(false)),
            closing_flag: Arc::new(AtomicBool::new(false)),
            busy: false,
            usb_refreshing: false,
            closing: false,
            recovering: false,
            stopping: false,
            pending_stop_rpcs: Vec::new(),
            pending_switch: None,
            session: 0,
            audio: None,
            media_proxy: None,
            media_active: false,
            media_command_id: 0,
            media_label: None,
            receiver: false,
            receiver_starting: false,
            receiver_restart_pending: false,
            receiver_generation: 0,
            receiver_auto_disabled: false,
            receiver_retry_at: None,
            receiver_retry_count: 0,
            receiver_error: None,
            ready: false,
            needs_support: false,
            receiver_deadline: None,
            next_discovery: Instant::now(),
            last_stats_poll: Instant::now() - Duration::from_secs(1),
            last_wireless_poll: Instant::now() - Duration::from_secs(1),
            recovery_started: SystemTime::now(),
            phase: "init".to_string(),
            message: "正在启动".to_string(),
            driver_status: "正在检测".to_string(),
            update_paths,
            update_status,
            update_busy: false,
            update_cancel: Arc::new(AtomicBool::new(false)),
            auto_update_triggered: false,
            startup_instant: Instant::now(),
            wireless_stall: WirelessStallTracker::new(),
        }
    }

    fn save_settings(&self) {
        if let Ok(json) = serde_json::to_string(&self.settings) {
            let _ = fs::write(&self.settings_path, json);
        }
    }

    fn find_device(&self, udid: &str) -> Option<DiscoveredDevice> {
        self.devices
            .iter()
            .find(|d| d.udid.eq_ignore_ascii_case(udid))
            .cloned()
    }

    fn selected_device(&self) -> Option<DiscoveredDevice> {
        let target = self.selected_udid.as_deref()?;
        self.find_device(target)
    }

    fn set_state(&mut self, phase: Option<&str>, message: Option<&str>) {
        if let Some(p) = phase {
            self.phase = p.to_string();
        }
        if let Some(m) = message {
            self.message = m.to_string();
        }
        self.publish_state();
    }

    fn refresh_idle_state(&mut self) {
        if !self.initialized || self.busy || self.closing || self.session != 0 {
            self.publish_state();
            return;
        }
        if self.media_active {
            self.phase = "streaming".to_string();
            self.message = self
                .media_label
                .clone()
                .unwrap_or_else(|| "视频流播放中".to_string());
            self.publish_state();
            return;
        }
        let (phase, message) = if self.ready {
            if self.devices.is_empty() {
                ("listening", "等待连接")
            } else {
                ("listening", "已就绪")
            }
        } else if self.receiver_starting || self.receiver {
            ("starting", "正在开启广播")
        } else if !self.usb_devices.is_empty() {
            ("idle", "已连接")
        } else if self.receiver_error.is_some() {
            ("error", "广播异常")
        } else {
            ("idle", "未连接")
        };
        self.phase = phase.to_string();
        self.message = message.to_string();
        self.publish_state();
    }

    fn publish_state(&self) {
        let pending = recovery::is_pending();
        let can_select = self.initialized && !self.busy && !self.closing;
        let can_start = can_select
            && self.session == 0
            && self
                .selected_device()
                .map(|d| {
                    if d.wireless {
                        self.ready
                    } else {
                        !self.needs_support && !pending
                    }
                })
                .unwrap_or(false);
        let state = KernelStateEvent {
            phase: self.phase.clone(),
            message: self.message.clone(),
            driver: self.driver_status.clone(),
            busy: self.busy,
            streaming: self.session != 0,
            mode: self.settings.mode,
            active_wireless: self.session != 0 && self.active_wireless,
            receiver: self.receiver || self.receiver_starting,
            ready: self.ready,
            receiver_error: self.receiver_error.clone(),
            needs_support: self.needs_support,
            receiver_name: self.settings.receiver_name.clone(),
            profile: self.settings.profile,
            compatibility_mode: self.settings.compatibility_mode,
            media_active: self.media_active,
            media_label: self.media_label.clone(),
            recovering: pending,
            can_start,
            can_stop: self.initialized && !self.busy && (self.session != 0 || self.media_active),
            can_select,
            selected: self.selected_udid.clone(),
        };
        if let Ok(val) = serde_json::to_value(state) {
            self.rpc.emit("state", val);
        }
    }

    fn publish_devices(&self) {
        let evt = DevicesEvent {
            list: self.devices.iter().map(|d| d.to_summary()).collect(),
            selected: self.selected_udid.clone(),
        };
        if let Ok(val) = serde_json::to_value(evt) {
            self.rpc.emit("devices", val);
        }
    }

    fn publish_update(&self) {
        if let Ok(val) = serde_json::to_value(&self.update_status) {
            self.rpc.emit("update", val);
        }
    }

    fn toast(&self, level: &str, text: impl Into<String>) {
        let evt = ToastEvent {
            level: level.to_string(),
            text: text.into(),
        };
        if let Ok(val) = serde_json::to_value(evt) {
            self.rpc.emit("toast", val);
        }
    }

    fn sync_devices(&mut self) {
        let mut merged = Vec::with_capacity(self.usb_devices.len() + self.wireless_devices.len());
        merged.extend(self.usb_devices.iter().cloned());
        merged.extend(self.wireless_devices.iter().cloned());
        let changed = merged != self.devices;
        self.devices = merged;
        if let Some(sel) = self.selected_udid.clone() {
            if self.find_device(&sel).is_none() {
                self.selected_udid = None;
            }
        }
        if changed {
            self.publish_devices();
            self.refresh_idle_state();
        }
    }

    fn require_idle(&self) -> Result<(), String> {
        if !self.initialized || self.busy || self.closing || self.session != 0 {
            return Err("当前操作尚未结束。".to_string());
        }
        Ok(())
    }

    fn run(&mut self, rx: mpsc::Receiver<CoreMsg>) {
        while let Ok(msg) = rx.recv() {
            match msg {
                CoreMsg::Request(req) => {
                    let is_shutdown = req.method == "shutdown";
                    self.handle_request(req);
                    if is_shutdown {
                        break;
                    }
                }
                CoreMsg::Tick => self.on_tick(),
                CoreMsg::Disconnected => {
                    self.shutdown_sync();
                    break;
                }
                CoreMsg::InitDone(res) => self.on_init_done(res),
                CoreMsg::RefreshDone(res) => self.on_refresh_done(res),
                CoreMsg::DriverPrepDone { udid, result } => self.on_driver_prep_done(&udid, result),
                CoreMsg::ReceiverStarted {
                    rpc_id,
                    generation,
                    result,
                } => self.on_receiver_started(rpc_id, generation, result),
                CoreMsg::SessionStarted {
                    rpc_id,
                    wireless,
                    device,
                    result,
                } => self.on_session_started(rpc_id, wireless, device, result),
                CoreMsg::StopFinished {
                    rpc_ids,
                    wireless,
                    stop_receiver,
                    elapsed_ms,
                    warning,
                } => self.on_stop_finished(rpc_ids, wireless, stop_receiver, elapsed_ms, warning),
                CoreMsg::UpdateProgress(status) => {
                    let done = matches!(
                        status.stage,
                        UpdateStage::Ready
                            | UpdateStage::Deferred
                            | UpdateStage::UpToDate
                            | UpdateStage::Error
                            | UpdateStage::Unconfigured
                            | UpdateStage::Idle
                    );
                    if done {
                        self.update_busy = false;
                    }
                    self.update_status = status;
                    self.publish_update();
                }
            }
        }
    }

    fn handle_request(&mut self, req: RpcRequest) {
        let id = req.id;
        let p = &req.params;
        match req.method.as_str() {
            "hello" => {
                let hello = HelloResult {
                    version: APP_VERSION.to_string(),
                    api: API_VERSION,
                    pid: std::process::id(),
                    default_output: icast_audio::default_output_device_name(),
                    settings: self.settings.clone(),
                    update: self.update_status.clone(),
                };
                self.rpc
                    .reply_ok(id, serde_json::to_value(hello).unwrap_or(Value::Null));
                if !self.initialized && !self.busy {
                    self.start_initialize();
                } else {
                    self.publish_devices();
                    self.publish_state();
                    self.publish_update();
                }
            }
            "surface.attach" => {
                let hwnd_str = p.get("hwnd").and_then(Value::as_str).unwrap_or("");
                match hwnd_str.parse::<isize>() {
                    Ok(parent) => match self.surface.attach(parent) {
                        Ok(child_hwnd) => {
                            if self.session != 0 {
                                if let Some(core) = &self.core {
                                    let _ = core.session_attach_preview(self.session, child_hwnd);
                                }
                            }
                            self.surface.set_streaming(self.session != 0);
                            self.rpc.reply_ok(id, json!(true));
                        }
                        Err(e) => self.rpc.reply_err(id, e),
                    },
                    Err(_) => self.rpc.reply_err(id, "无效的窗口句柄。"),
                }
            }
            "surface.bounds" => {
                let bounds = SurfaceBounds {
                    x: p.get("x").and_then(Value::as_i64).unwrap_or(0) as i32,
                    y: p.get("y").and_then(Value::as_i64).unwrap_or(0) as i32,
                    width: p.get("width").and_then(Value::as_i64).unwrap_or(1) as i32,
                    height: p.get("height").and_then(Value::as_i64).unwrap_or(1) as i32,
                    radius: p.get("radius").and_then(Value::as_i64).unwrap_or(0) as i32,
                    visible: p.get("visible").and_then(Value::as_bool).unwrap_or(true),
                };
                let resized = self.surface.set_bounds(bounds);
                if resized && self.session != 0 {
                    if let Some(core) = &self.core {
                        core.session_force_preview_refresh(self.session);
                    }
                }
                self.rpc.reply_ok(id, json!(true));
            }
            "surface.raise" => {
                self.surface.raise();
                if self.session != 0 {
                    if let Some(core) = &self.core {
                        core.session_force_preview_refresh(self.session);
                    }
                }
                self.rpc.reply_ok(id, json!(true));
            }
            "mode.select" => {
                // Both wired USB and AirPlay broadcast stay active simultaneously.
                if let Some(raw) = p.get("mode").and_then(Value::as_str) {
                    if let Some(mode) = match raw {
                        "usb" => Some(ConnectionMode::Usb),
                        "airplay" => Some(ConnectionMode::Airplay),
                        _ => None,
                    } {
                        self.settings.mode = mode;
                        self.save_settings();
                    }
                }
                self.publish_state();
                self.rpc.reply_ok(id, json!(true));
            }
            "receiver.start" => {
                if !self.initialized || self.closing {
                    self.rpc.reply_err(id, "投屏服务尚未初始化。");
                    return;
                }
                if self.receiver && self.ready {
                    self.rpc.reply_ok(id, json!(true));
                    return;
                }
                if self.receiver_starting {
                    self.rpc.reply_err(id, "无线广播正在启动。");
                    return;
                }
                self.receiver_auto_disabled = false;
                self.start_wireless_receiver(id, false);
            }
            "receiver.stop" => {
                if self.busy {
                    self.rpc.reply_err(id, "当前无法关闭无线接收。");
                    return;
                }
                self.receiver_auto_disabled = true;
                self.receiver_restart_pending = false;
                self.receiver_retry_at = None;
                self.receiver_generation = self.receiver_generation.wrapping_add(1);
                self.pending_switch = None;
                if self.session != 0 && self.active_wireless {
                    self.begin_stop_session(Some(id), true);
                } else {
                    if let Some(core) = &self.core {
                        core.wireless_receiver_stop();
                    }
                    self.receiver = false;
                    self.ready = false;
                    self.receiver_error = None;
                    self.wireless_devices.clear();
                    self.sync_devices();
                    self.refresh_idle_state();
                    self.rpc.reply_ok(id, json!(true));
                }
            }
            "usb.support" => {
                if let Err(e) = self.require_idle() {
                    self.rpc.reply_err(id, e);
                    return;
                }
                if !self.needs_support || recovery::is_pending() {
                    self.rpc.reply_err(id, "当前无需安装 Apple USB 支持。");
                    return;
                }
                match driver::open_apple_support(&self.config.kernel_dir) {
                    Ok(()) => self.rpc.reply_ok(id, json!(true)),
                    Err(e) => self.rpc.reply_err(id, e),
                }
            }
            "devices.select" => {
                let udid = p.get("udid").and_then(Value::as_str).unwrap_or("");
                if udid.is_empty() {
                    self.rpc.reply_err(id, "设备已断开。");
                    return;
                }
                self.activate_device(id, udid);
            }
            "devices.refresh" => {
                self.next_discovery = Instant::now();
                self.rpc.reply_ok(id, json!(true));
                if self.session == 0 || self.active_wireless {
                    self.start_usb_refresh();
                }
            }
            "session.start" => {
                let target = p
                    .get("udid")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or_else(|| self.selected_udid.clone());
                let Some(udid) = target else {
                    self.rpc.reply_err(id, "设备尚未就绪。");
                    return;
                };
                self.activate_device(id, &udid);
            }
            "session.stop" => {
                if self.busy && !self.stopping {
                    self.rpc.reply_err(id, "操作进行中。");
                    return;
                }
                self.pending_switch = None;
                if self.media_active {
                    self.stop_media_cast_local(true);
                }
                if self.session != 0 {
                    self.begin_stop_session(Some(id), false);
                } else {
                    self.rpc.reply_ok(id, json!(true));
                }
            }
            "media.state" => {
                if let Some(core) = &self.core {
                    let cmd_id = p
                        .get("commandId")
                        .and_then(Value::as_u64)
                        .filter(|&v| v != 0)
                        .unwrap_or(self.media_command_id);
                    let duration = p.get("duration").and_then(Value::as_f64).unwrap_or(0.0);
                    let position = p.get("position").and_then(Value::as_f64).unwrap_or(0.0);
                    let rate = p.get("rate").and_then(Value::as_f64).unwrap_or(0.0);
                    if cmd_id != 0 {
                        let _ = core.media_cast_set_playback_state(cmd_id, duration, position, rate);
                    }
                }
                self.rpc.reply_ok(id, json!(true));
            }
            "media.stop" => {
                self.stop_media_cast_local(true);
                self.rpc.reply_ok(id, json!(true));
            }
            "audio.volume" => {
                if let Some(v) = p.get("volume").and_then(Value::as_f64) {
                    self.settings.volume = v.clamp(0.0, 100.0);
                }
                if let Some(m) = p.get("mute").and_then(Value::as_bool) {
                    self.settings.mute = m;
                }
                if let Some(audio) = &self.audio {
                    audio.set_volume(
                        self.settings.volume,
                        self.settings.mute || self.media_active,
                    );
                }
                self.rpc.reply_ok(id, json!(true));
            }
            "audio.output" => {
                let name = self
                    .audio
                    .as_ref()
                    .and_then(|a| a.stats().output_name)
                    .or_else(icast_audio::default_output_device_name);
                self.rpc
                    .reply_ok(id, serde_json::to_value(name).unwrap_or(Value::Null));
            }
            "settings.update" => match self.apply_settings_update(p) {
                Ok(()) => self.rpc.reply_ok(
                    id,
                    serde_json::to_value(&self.settings).unwrap_or(Value::Null),
                ),
                Err(e) => self.rpc.reply_err(id, e),
            },
            "session.screenshot" => {
                let path_str = p.get("path").and_then(Value::as_str).unwrap_or("");
                if self.busy || self.session == 0 {
                    self.rpc.reply_err(id, "当前没有正在进行的投屏。");
                    return;
                }
                if path_str.is_empty() {
                    self.rpc.reply_err(id, "未指定保存位置。");
                    return;
                }
                let Some(core) = self.core.clone() else {
                    self.rpc.reply_err(id, "投屏服务未就绪。");
                    return;
                };
                let handle = self.session;
                let dest = PathBuf::from(path_str);
                let rpc = self.rpc.clone();
                thread::spawn(move || match core.copy_latest_video_frame_bgra(handle) {
                    Ok((info, pixels)) => match screenshot::save_bgra_png(&info, &pixels, &dest) {
                        Ok(()) => rpc.reply_ok(id, json!(dest.to_string_lossy())),
                        Err(e) => rpc.reply_err(id, e),
                    },
                    Err(e) => rpc.reply_err(id, e.to_string()),
                });
            }
            "diagnostics" => {
                let Some(core) = self.core.clone() else {
                    self.rpc.reply_err(id, "投屏服务尚未初始化。");
                    return;
                };
                let count = self.devices.len();
                let rpc = self.rpc.clone();
                thread::spawn(move || match core.environment() {
                    Ok(env) => rpc.reply_ok(id, json!(format_diagnostics(&env, count))),
                    Err(e) => rpc.reply_err(id, e.to_string()),
                });
            }
            "update.status" => {
                self.rpc.reply_ok(
                    id,
                    serde_json::to_value(&self.update_status).unwrap_or(Value::Null),
                );
            }
            "update.check" => {
                let auto_download = p
                    .get("autoDownload")
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                self.start_update_check(auto_download, true);
                self.rpc.reply_ok(id, json!(true));
            }
            "update.defer" => match set_apply_on_restart(&self.update_paths, true) {
                Ok(Some(pending)) => {
                    self.update_status =
                        status_from_pending(APP_VERSION, &self.settings.update_repo, &pending);
                    self.publish_update();
                    self.rpc.reply_ok(
                        id,
                        serde_json::to_value(&self.update_status).unwrap_or(Value::Null),
                    );
                }
                Ok(None) => self.rpc.reply_err(id, "当前没有待安装的更新。"),
                Err(e) => self.rpc.reply_err(id, e.to_string()),
            },
            "update.cancel" => {
                self.update_cancel.store(true, Ordering::Relaxed);
                clear_pending(&self.update_paths);
                self.update_status = UpdateStatus::idle(APP_VERSION, &self.settings.update_repo);
                self.publish_update();
                self.rpc.reply_ok(id, json!(true));
            }
            "update.prepare_restart" => match load_pending(&self.update_paths) {
                Some(pending) => self
                    .rpc
                    .reply_ok(id, serde_json::to_value(pending).unwrap_or(Value::Null)),
                None => self.rpc.reply_err(id, "当前没有已就绪的更新包。"),
            },
            "shutdown" => {
                self.shutdown_sync();
                self.rpc.reply_ok(id, json!(true));
            }
            other => self.rpc.reply_err(id, format!("未知内核方法：{other}")),
        }
    }

    fn apply_settings_update(&mut self, p: &Value) -> Result<(), String> {
        let mut restart_receiver = false;
        if p.get("receiverName").is_some()
            || p.get("profile").is_some()
            || p.get("compatibilityMode").is_some()
        {
            if self.session != 0 || self.busy {
                return Err("请先停止当前投屏。".to_string());
            }
            let next_name = match p.get("receiverName").and_then(Value::as_str) {
                Some(raw) => Some(airplay::validate_receiver_name(raw)?),
                None => None,
            };
            let next_profile = match p.get("profile").and_then(Value::as_str) {
                Some("maximum") => Some(AirPlayProfile::Maximum),
                Some("1080p") => Some(AirPlayProfile::P1080),
                Some("720p") => Some(AirPlayProfile::P720),
                Some(_) => return Err("无线画质无效。".to_string()),
                None => None,
            };
            let next_compat = p.get("compatibilityMode").and_then(Value::as_bool);
            if let Some(name) = next_name {
                if self.settings.receiver_name != name {
                    self.settings.receiver_name = name;
                    restart_receiver = true;
                }
            }
            if let Some(prof) = next_profile {
                if self.settings.profile != prof {
                    self.settings.profile = prof;
                    restart_receiver = true;
                }
            }
            if let Some(compat) = next_compat {
                if self.settings.compatibility_mode != compat {
                    self.settings.compatibility_mode = compat;
                    restart_receiver = true;
                    if self.media_active {
                        self.stop_media_cast_local(true);
                    }
                }
            }
        }
        if let Some(dec) = p.get("decoder").and_then(Value::as_u64) {
            self.settings.decoder = (dec as u32).min(2);
        }
        if let Some(auto) = p.get("autoUpdate").and_then(Value::as_bool) {
            self.settings.auto_update = auto;
        }
        if let Some(repo) = p.get("updateRepo").and_then(Value::as_str) {
            let trimmed = repo.trim();
            if trimmed.is_empty() {
                self.settings.update_repo.clear();
            } else {
                self.settings.update_repo =
                    icast_updater::validate_repo(trimmed).map_err(|e| e.to_string())?;
            }
            if !self.update_busy && load_pending(&self.update_paths).is_none() {
                self.update_status = UpdateStatus::idle(APP_VERSION, &self.settings.update_repo);
                self.publish_update();
            }
        }
        self.save_settings();
        if restart_receiver && self.initialized && !self.receiver_auto_disabled {
            self.start_wireless_receiver(0, true);
        } else {
            self.publish_state();
        }
        Ok(())
    }

    fn start_initialize(&mut self) {
        self.busy = true;
        self.init_abort.store(false, Ordering::Release);
        self.set_state(Some("init"), Some("正在启动"));
        let dir = self.config.kernel_dir.clone();
        let tx = self.tx.clone();
        let abort = Arc::clone(&self.init_abort);
        thread::spawn(move || {
            let res = NativeCore::load(&dir)
                .and_then(|core| {
                    core.initialize()?;
                    if abort.load(Ordering::Acquire) {
                        core.shutdown();
                        return Err(crate::native_abi::NativeError::Other(
                            "初始化已取消".to_string(),
                        ));
                    }
                    Ok(Arc::new(core))
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(CoreMsg::InitDone(res));
        });
    }

    fn on_init_done(&mut self, res: Result<Arc<NativeCore>, String>) {
        self.busy = false;
        if self.closing {
            if let Ok(core) = res {
                core.shutdown();
            }
            return;
        }
        match res {
            Ok(core) => {
                self.core = Some(core);
                self.initialized = true;
                self.publish_update();
                self.start_wireless_receiver(0, false);
                self.start_usb_refresh();
            }
            Err(err) => {
                self.set_state(Some("error"), Some("初始化失败"));
                self.toast("error", err);
            }
        }
    }

    fn start_wireless_receiver(&mut self, rpc_id: u64, restart: bool) {
        let Some(core) = self.core.clone() else {
            self.rpc.reply_err(rpc_id, "投屏服务尚未初始化。");
            return;
        };
        if self.receiver_starting {
            // Serialize receiver stop/start transitions so rapid setting edits
            // never spawn overlapping host lifecycle threads.
            self.receiver_restart_pending = true;
            self.ready = false;
            self.refresh_idle_state();
            self.rpc.reply_ok(rpc_id, json!(true));
            return;
        }
        self.receiver_generation = self.receiver_generation.wrapping_add(1);
        let generation = self.receiver_generation;
        self.receiver_starting = true;
        self.receiver_restart_pending = false;
        self.receiver_retry_at = None;
        self.receiver_error = None;
        self.ready = false;
        if restart {
            self.receiver = false;
            self.wireless_devices.clear();
            self.sync_devices();
        }
        self.refresh_idle_state();

        let kernel_dir = self.config.kernel_dir.clone();
        let name = self.settings.receiver_name.clone();
        let profile = self.settings.profile;
        let compatibility_mode = self.settings.compatibility_mode;
        let closing = Arc::clone(&self.closing_flag);
        let tx = self.tx.clone();
        thread::spawn(move || {
            if restart {
                core.wireless_receiver_stop();
            }
            if closing.load(Ordering::Acquire) {
                return;
            }
            let res = airplay::start(&core, &kernel_dir, &name, profile, compatibility_mode);
            if res.is_err() || closing.load(Ordering::Acquire) {
                core.wireless_receiver_stop();
            }
            let _ = tx.send(CoreMsg::ReceiverStarted {
                rpc_id,
                generation,
                result: res,
            });
        });
    }

    fn on_tick(&mut self) {
        if self.closing {
            return;
        }
        // Trigger background auto-update check 4 seconds after startup when configured.
        if !self.auto_update_triggered
            && self.initialized
            && self.settings.auto_update
            && !self.settings.update_repo.trim().is_empty()
            && self.startup_instant.elapsed() >= Duration::from_secs(4)
        {
            self.auto_update_triggered = true;
            if load_pending(&self.update_paths).is_none() {
                self.start_update_check(true, false);
            }
        }

        if !self.initialized {
            return;
        }

        if self.ready && !self.settings.compatibility_mode {
            if let Some(core) = self.core.clone() {
                self.poll_media_cast(&core);
            }
        }

        let now = Instant::now();
        if now.duration_since(self.last_wireless_poll) >= Duration::from_millis(450) {
            self.last_wireless_poll = now;
            self.tick_wireless();
        }

        if self.session != 0 && now.duration_since(self.last_stats_poll) >= Duration::from_millis(450) {
            self.last_stats_poll = now;
            self.poll_stream_stats();
        }

        if self.busy {
            return;
        }

        // Skip USB enumeration while an active wired USB session owns the bus.
        if self.session != 0 && !self.active_wireless {
            return;
        }

        if recovery::is_pending() {
            if !self.recovering {
                self.recovering = true;
                self.recovery_started = SystemTime::now();
                self.driver_status = "恢复中".to_string();
                self.publish_state();
            }
            return;
        }
        if self.recovering {
            self.recovering = false;
            self.next_discovery = Instant::now();
            if let Some(failure) =
                recovery::latest_failure(&self.config.logs_dir, self.recovery_started)
            {
                self.toast("warning", failure);
            }
            self.publish_state();
        }
        if !self.usb_refreshing && Instant::now() >= self.next_discovery {
            self.start_usb_refresh();
        }
    }

    fn tick_wireless(&mut self) {
        if self.receiver_starting {
            return;
        }
        if !self.receiver {
            if !self.receiver_auto_disabled && !self.busy {
                if let Some(at) = self.receiver_retry_at {
                    if Instant::now() >= at {
                        self.start_wireless_receiver(0, false);
                    }
                }
            }
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        match airplay::ready(&core) {
            Ok(false) => {
                if let Some(deadline) = self.receiver_deadline {
                    if Instant::now() > deadline {
                        core.wireless_receiver_stop();
                        self.receiver = false;
                        self.ready = false;
                        self.receiver_error =
                            Some("AirPlay 注册超时，请检查局域网和防火墙。".to_string());
                        if self.receiver_retry_count < 3 && !self.receiver_auto_disabled {
                            self.receiver_retry_count += 1;
                            self.receiver_retry_at = Some(Instant::now() + Duration::from_secs(5));
                        }
                        self.wireless_devices.clear();
                        self.sync_devices();
                        if self.session != 0 && self.active_wireless {
                            self.begin_stop_session(None, false);
                        } else {
                            self.refresh_idle_state();
                        }
                        self.toast("error", "AirPlay 注册超时，请检查局域网和防火墙。");
                    }
                }
            }
            Ok(true) => {
                let became_ready = !self.ready;
                self.ready = true;
                self.receiver_error = None;
                self.receiver_retry_count = 0;
                match core.devices(true) {
                    Ok(found) => {
                        if found != self.wireless_devices {
                            self.wireless_devices = found;
                            self.sync_devices();
                        } else if became_ready {
                            self.refresh_idle_state();
                        }
                        if self.session != 0 && self.active_wireless && !self.busy {
                            let still_present = self
                                .active
                                .as_ref()
                                .map(|a| {
                                    self.wireless_devices
                                        .iter()
                                        .any(|d| d.udid.eq_ignore_ascii_case(&a.udid))
                                })
                                .unwrap_or(false);
                            if !still_present {
                                self.begin_stop_session(None, false);
                            }
                        }
                    }
                    Err(e) => {
                        self.handle_wireless_receiver_lost(e.to_string());
                    }
                }
            }
            Err(e) => {
                self.handle_wireless_receiver_lost(e);
            }
        }
    }

    fn stop_media_cast_local(&mut self, notify_receiver: bool) {
        if let Some(proxy) = &self.media_proxy {
            proxy.clear_session();
        }
        let was_active = self.media_active;
        let cmd_id = self.media_command_id;
        self.media_active = false;
        self.media_label = None;
        self.surface.set_media_overlay(false);
        if notify_receiver {
            if let Some(core) = &self.core {
                let _ = core.media_cast_request_stop();
            }
        }
        if let Some(audio) = &self.audio {
            audio.set_volume(self.settings.volume, self.settings.mute);
        }
        if self.session != 0 {
            self.surface.raise();
            if let Some(core) = &self.core {
                core.session_force_preview_refresh(self.session);
            }
        }
        if was_active {
            let evt = MediaCastEvent {
                action: "stop".to_string(),
                command_id: cmd_id,
                proxy_url: None,
                kind: None,
                live: false,
                duration: 0.0,
                position: 0.0,
                volume: self.settings.volume / 100.0,
                mute_specified: false,
                muted: self.settings.mute,
                source_label: None,
            };
            if let Ok(val) = serde_json::to_value(evt) {
                self.rpc.emit("media", val);
            }
            self.refresh_idle_state();
        }
    }

    fn poll_media_cast(&mut self, core: &NativeCore) {
        for _ in 0..16 {
            let Ok(Some(cmd)) = core.media_cast_get_request() else {
                break;
            };
            self.media_command_id = cmd.command_id;
            match cmd.command {
                MediaCastCommandKind::Play => {
                    if self.media_proxy.is_none() {
                        match MediaProxy::start() {
                            Ok(proxy) => self.media_proxy = Some(proxy),
                            Err(err) => {
                                let _ = core.media_cast_request_stop();
                                self.toast("error", format!("视频流代理启动失败：{err}"));
                                continue;
                            }
                        }
                    }
                    let Some(proxy) = &self.media_proxy else {
                        continue;
                    };
                    match proxy.register_play_url(&cmd.url) {
                        Ok(prepared) => {
                            self.media_active = true;
                            self.media_label = Some(prepared.source_label.clone());
                            self.surface.set_media_overlay(true);
                            if let Some(audio) = &self.audio {
                                audio.set_volume(self.settings.volume, true);
                            }
                            let mute_specified = (cmd.flags & MEDIA_CAST_FLAG_MUTE_SPECIFIED) != 0;
                            let muted = (cmd.flags & MEDIA_CAST_FLAG_MUTED) != 0;
                            let evt = MediaCastEvent {
                                action: "play".to_string(),
                                command_id: cmd.command_id,
                                proxy_url: Some(prepared.proxy_url),
                                kind: Some(prepared.kind),
                                live: prepared.likely_live,
                                duration: if cmd.duration.is_finite() && cmd.duration > 0.0 {
                                    cmd.duration
                                } else {
                                    0.0
                                },
                                position: if cmd.start_position.is_finite()
                                    && cmd.start_position > 0.0
                                {
                                    cmd.start_position
                                } else {
                                    0.0
                                },
                                volume: if cmd.volume.is_finite() {
                                    cmd.volume.clamp(0.0, 1.0)
                                } else {
                                    self.settings.volume / 100.0
                                },
                                mute_specified,
                                muted,
                                source_label: Some(prepared.source_label),
                            };
                            if let Ok(val) = serde_json::to_value(evt) {
                                self.rpc.emit("media", val);
                            }
                            self.refresh_idle_state();
                        }
                        Err(err) => {
                            let _ = core.media_cast_request_stop();
                            self.toast("warning", format!("已拦截无效的视频流地址：{err}"));
                        }
                    }
                }
                MediaCastCommandKind::Stop => {
                    self.stop_media_cast_local(false);
                }
                MediaCastCommandKind::Pause => {
                    if self.media_active {
                        let evt = MediaCastEvent {
                            action: "pause".to_string(),
                            command_id: cmd.command_id,
                            proxy_url: None,
                            kind: None,
                            live: false,
                            duration: 0.0,
                            position: cmd.start_position.max(0.0),
                            volume: self.settings.volume / 100.0,
                            mute_specified: false,
                            muted: self.settings.mute,
                            source_label: self.media_label.clone(),
                        };
                        if let Ok(val) = serde_json::to_value(evt) {
                            self.rpc.emit("media", val);
                        }
                    }
                }
                MediaCastCommandKind::Resume => {
                    if self.media_active {
                        let evt = MediaCastEvent {
                            action: "resume".to_string(),
                            command_id: cmd.command_id,
                            proxy_url: None,
                            kind: None,
                            live: false,
                            duration: 0.0,
                            position: cmd.start_position.max(0.0),
                            volume: self.settings.volume / 100.0,
                            mute_specified: false,
                            muted: self.settings.mute,
                            source_label: self.media_label.clone(),
                        };
                        if let Ok(val) = serde_json::to_value(evt) {
                            self.rpc.emit("media", val);
                        }
                    }
                }
                MediaCastCommandKind::Seek => {
                    if self.media_active {
                        let pos = if cmd.start_position.is_finite() && cmd.start_position >= 0.0 {
                            cmd.start_position
                        } else {
                            0.0
                        };
                        let evt = MediaCastEvent {
                            action: "seek".to_string(),
                            command_id: cmd.command_id,
                            proxy_url: None,
                            kind: None,
                            live: false,
                            duration: 0.0,
                            position: pos,
                            volume: self.settings.volume / 100.0,
                            mute_specified: false,
                            muted: self.settings.mute,
                            source_label: self.media_label.clone(),
                        };
                        if let Ok(val) = serde_json::to_value(evt) {
                            self.rpc.emit("media", val);
                        }
                    }
                }
                MediaCastCommandKind::Volume => {
                    if self.media_active {
                        let vol = if cmd.volume.is_finite() {
                            cmd.volume.clamp(0.0, 1.0)
                        } else {
                            self.settings.volume / 100.0
                        };
                        let mute_specified = (cmd.flags & MEDIA_CAST_FLAG_MUTE_SPECIFIED) != 0;
                        let muted = (cmd.flags & MEDIA_CAST_FLAG_MUTED) != 0;
                        self.settings.volume = (vol * 100.0).clamp(0.0, 100.0);
                        if mute_specified {
                            self.settings.mute = muted;
                        }
                        let evt = MediaCastEvent {
                            action: "volume".to_string(),
                            command_id: cmd.command_id,
                            proxy_url: None,
                            kind: None,
                            live: false,
                            duration: 0.0,
                            position: 0.0,
                            volume: vol,
                            mute_specified,
                            muted,
                            source_label: self.media_label.clone(),
                        };
                        if let Ok(val) = serde_json::to_value(evt) {
                            self.rpc.emit("media", val);
                        }
                    }
                }
                MediaCastCommandKind::None => {}
            }
        }
    }

    fn handle_wireless_receiver_lost(&mut self, error: String) {
        if self.media_active {
            self.stop_media_cast_local(false);
        }
        if let Some(core) = &self.core {
            core.wireless_receiver_stop();
        }
        self.receiver = false;
        self.ready = false;
        self.receiver_error = Some(error.clone());
        self.wireless_devices.clear();
        self.sync_devices();
        if self.session != 0 && self.active_wireless {
            self.begin_stop_session(None, false);
        } else {
            self.refresh_idle_state();
        }
        if self.receiver_retry_count < 3 && !self.receiver_auto_disabled {
            self.receiver_retry_count += 1;
            self.receiver_retry_at = Some(Instant::now() + Duration::from_secs(5));
        }
        self.toast("warning", format!("无线广播已断开，正在尝试恢复：{error}"));
    }

    fn start_usb_refresh(&mut self) {
        if !self.initialized
            || self.usb_refreshing
            || self.closing
            || (self.session != 0 && !self.active_wireless)
        {
            return;
        }
        if recovery::is_pending() {
            self.publish_state();
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        self.usb_refreshing = true;
        let interval = if self.session != 0 { 5 } else { 3 };
        self.next_discovery = Instant::now() + Duration::from_secs(interval);
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = (|| {
                let env = core.environment().map_err(|e| e.to_string())?;
                let list = core.devices(false).map_err(|e| e.to_string())?;
                let available =
                    env.service_running != 0 && env.standard_mux != 0 && driver::has_apple_driver();
                Ok((env, list, available))
            })();
            let _ = tx.send(CoreMsg::RefreshDone(res));
        });
    }

    fn on_refresh_done(
        &mut self,
        res: Result<(EnvironmentInfo, Vec<DiscoveredDevice>, bool), String>,
    ) {
        self.usb_refreshing = false;
        if self.closing {
            return;
        }
        match res {
            Ok((env, found, available)) => {
                self.needs_support = !available;
                self.prepared_devices
                    .retain(|id| found.iter().any(|d| d.udid.eq_ignore_ascii_case(id)));
                self.usb_devices = found;
                if self.needs_support {
                    self.driver_status = if env.service_installed == 0 {
                        "未安装".to_string()
                    } else if env.service_running == 0 {
                        "服务未运行".to_string()
                    } else {
                        "需要修复".to_string()
                    };
                } else if self.usb_devices.is_empty() {
                    self.driver_status = "可用".to_string();
                }
                self.sync_devices();
                self.refresh_idle_state();
                if !self.usb_devices.is_empty() && self.session == 0 && !self.busy {
                    self.maybe_prepare_driver();
                }
            }
            Err(e) => {
                self.driver_status = e;
                self.publish_state();
            }
        }
    }

    fn maybe_prepare_driver(&mut self) {
        let Some(selected) = self.usb_devices.first().cloned() else {
            return;
        };
        if self.needs_support
            || self.busy
            || self.closing
            || self.session != 0
            || recovery::is_pending()
        {
            return;
        }
        if !self.prepared_devices.insert(selected.udid.clone()) {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        self.busy = true;
        self.set_state(Some("preparing"), None);
        let kernel_dir = self.config.kernel_dir.clone();
        let tx = self.tx.clone();
        let udid = selected.udid.clone();
        thread::spawn(move || {
            let mut last = "USB 采集接口已就绪".to_string();
            let res = driver::ensure_for_device(&core, &kernel_dir, &selected, |msg| {
                last = msg.to_string();
            })
            .map(|_| last);
            let _ = tx.send(CoreMsg::DriverPrepDone { udid, result: res });
        });
    }

    fn on_driver_prep_done(&mut self, _udid: &str, result: Result<String, String>) {
        self.busy = false;
        match result {
            Ok(text) => self.driver_status = text,
            Err(e) => {
                self.driver_status = e.clone();
                if e != "安装已取消" {
                    self.toast("warning", e);
                }
            }
        }
        self.refresh_idle_state();
    }

    fn on_receiver_started(&mut self, rpc_id: u64, generation: u64, result: Result<(), String>) {
        self.receiver_starting = false;
        if self.closing || self.receiver_auto_disabled || generation != self.receiver_generation {
            if result.is_ok() {
                if let Some(core) = &self.core {
                    core.wireless_receiver_stop();
                }
            }
            self.rpc.reply_ok(rpc_id, json!(true));
            return;
        }
        if self.receiver_restart_pending {
            self.receiver_restart_pending = false;
            self.rpc.reply_ok(rpc_id, json!(true));
            self.start_wireless_receiver(0, true);
            return;
        }
        match result {
            Ok(()) => {
                self.receiver = true;
                self.ready = false;
                self.receiver_error = None;
                self.receiver_deadline = Some(Instant::now() + Duration::from_secs(15));
                self.refresh_idle_state();
                self.rpc.reply_ok(rpc_id, json!(true));
            }
            Err(e) => {
                self.receiver = false;
                self.ready = false;
                self.receiver_error = Some(e.clone());
                if self.receiver_retry_count < 3 && !self.receiver_auto_disabled {
                    self.receiver_retry_count += 1;
                    self.receiver_retry_at = Some(Instant::now() + Duration::from_secs(5));
                }
                self.refresh_idle_state();
                if rpc_id != 0 {
                    self.rpc.reply_err(rpc_id, e);
                } else if self.receiver_retry_count == 1 {
                    self.toast("warning", format!("无线广播启动失败：{e}"));
                }
            }
        }
    }

    fn activate_device(&mut self, rpc_id: u64, udid: &str) {
        if !self.initialized || self.busy || self.closing {
            self.rpc.reply_err(rpc_id, "当前操作尚未结束。");
            return;
        }
        let Some(chosen) = self.find_device(udid) else {
            self.rpc.reply_err(rpc_id, "设备已断开。");
            return;
        };
        if self.media_active {
            self.stop_media_cast_local(true);
        }
        if self.session != 0 {
            let already_active = self
                .active
                .as_ref()
                .map(|a| a.udid.eq_ignore_ascii_case(&chosen.udid))
                .unwrap_or(false);
            if already_active {
                self.surface.raise();
                self.rpc.reply_ok(rpc_id, json!(true));
                return;
            }
            if chosen.wireless && !self.ready {
                self.rpc.reply_err(rpc_id, "无线广播尚未就绪。");
                return;
            }
            if !chosen.wireless && self.needs_support {
                self.rpc.reply_err(rpc_id, "请先配置 Apple USB 支持。");
                return;
            }
            if !chosen.wireless && recovery::is_pending() {
                self.rpc.reply_err(rpc_id, "USB 设备正在恢复，请稍后再试。");
                return;
            }
            self.pending_switch = Some((chosen.udid.clone(), rpc_id));
            self.selected_udid = Some(chosen.udid.clone());
            self.publish_devices();
            self.begin_stop_session(None, false);
            return;
        }
        self.selected_udid = Some(chosen.udid.clone());
        self.publish_devices();
        self.start_session_for(rpc_id, chosen);
    }

    fn start_session_for(&mut self, rpc_id: u64, chosen: DiscoveredDevice) {
        let wireless = chosen.wireless;
        if wireless && !self.ready {
            self.rpc.reply_err(rpc_id, "无线广播尚未就绪。");
            return;
        }
        if !wireless && (self.needs_support || recovery::is_pending()) {
            self.rpc.reply_err(
                rpc_id,
                if self.needs_support {
                    "请先配置 Apple USB 支持。"
                } else {
                    "USB 设备正在恢复，请稍后再试。"
                },
            );
            return;
        }
        if self.surface.hwnd() == 0 {
            self.rpc.reply_err(rpc_id, "预览窗口尚未就绪。");
            return;
        }
        let Some(core) = self.core.clone() else {
            self.rpc.reply_err(rpc_id, "投屏服务未就绪。");
            return;
        };
        self.busy = true;
        self.set_state(Some("starting"), Some("正在连接"));
        let kernel_dir = self.config.kernel_dir.clone();
        let decoder = if wireless { 0 } else { self.settings.decoder };
        let tx = self.tx.clone();
        thread::spawn(move || {
            let res = (|| {
                if !wireless {
                    let ready = driver::ensure_for_device(&core, &kernel_dir, &chosen, |_| {})?;
                    if !ready {
                        return Err("驱动已安装，请重新插拔数据线后再次点击设备。".to_string());
                    }
                }
                let opts = CaptureOptions::for_session(
                    if wireless { "" } else { &chosen.product_type },
                    decoder,
                    false,
                );
                core.session_create(wireless, &chosen.udid, &opts)
                    .map_err(|e| e.to_string())
            })();
            let _ = tx.send(CoreMsg::SessionStarted {
                rpc_id,
                wireless,
                device: chosen,
                result: res,
            });
        });
    }

    fn on_session_started(
        &mut self,
        rpc_id: u64,
        wireless: bool,
        device: DiscoveredDevice,
        result: Result<u64, String>,
    ) {
        let Some(core) = self.core.clone() else {
            self.busy = false;
            self.rpc.reply_err(rpc_id, "投屏服务已关闭。");
            return;
        };
        match result {
            Ok(handle) => {
                let hwnd = self.surface.hwnd();
                if let Err(e) = core.session_attach_preview(handle, hwnd) {
                    core.session_detach_preview(handle, hwnd);
                    let _ = core.session_stop(handle);
                    core.session_destroy(handle);
                    self.busy = false;
                    self.selected_udid = None;
                    self.publish_devices();
                    self.refresh_idle_state();
                    self.rpc.reply_err(rpc_id, e.to_string());
                    return;
                }
                self.session = handle;
                self.active_wireless = wireless;
                self.selected_udid = Some(device.udid.clone());
                self.active = Some(device);
                self.wireless_stall.reset();
                self.surface.set_streaming(true);
                self.publish_devices();

                let audio_core = Arc::clone(&core);
                let mode = if wireless {
                    AudioBufferingMode::NetworkJitter
                } else {
                    AudioBufferingMode::LowLatency
                };
                let player = SharedAudioPlayer::start(
                    mode,
                    self.config.logs_dir.clone(),
                    self.settings.volume,
                    self.settings.mute,
                    move |after_seq, buf| match audio_core
                        .copy_next_audio_packet(handle, after_seq, buf)
                    {
                        Ok((RESULT_OK, info, len)) => PacketFetch::Packet {
                            header: AudioPacketHeader {
                                sequence: info.sequence,
                                sample_rate: info.sample_rate,
                                channels: info.channels,
                                bits_per_sample: info.bits_per_sample,
                            },
                            len,
                        },
                        Ok((RESULT_BACKEND_UNAVAILABLE, _, _)) => PacketFetch::Empty,
                        Ok((RESULT_BUFFER_TOO_SMALL, _, required)) => {
                            PacketFetch::BufferTooSmall(required)
                        }
                        Ok((code, _, _)) => PacketFetch::Error(format!(
                            "{} ({code})",
                            audio_core.last_error_message()
                        )),
                        Err(e) => PacketFetch::Error(e.to_string()),
                    },
                );
                self.audio = Some(player);
                self.busy = false;
                self.set_state(Some("starting"), Some("等待画面"));
                self.rpc.reply_ok(rpc_id, json!(true));
            }
            Err(e) => {
                self.busy = false;
                self.selected_udid = None;
                self.publish_devices();
                self.refresh_idle_state();
                self.toast("error", &e);
                self.rpc.reply_err(rpc_id, e);
            }
        }
    }

    fn begin_stop_session(&mut self, rpc_id: Option<u64>, stop_receiver: bool) {
        if let Some(id) = rpc_id {
            self.pending_stop_rpcs.push(id);
        }
        if self.stopping {
            return;
        }
        if self.session == 0 && !stop_receiver {
            for id in self.pending_stop_rpcs.drain(..) {
                self.rpc.reply_ok(id, json!(true));
            }
            return;
        }

        self.stopping = true;
        self.busy = true;
        self.wireless_stall.reset();
        self.recovery_started = SystemTime::now();
        let handle = self.session;
        let wireless = self.active_wireless;
        self.session = 0;
        self.active_wireless = false;
        let hwnd = self.surface.hwnd();
        let mut player = self.audio.take();
        if let Some(p) = &player {
            p.request_stop();
        }
        self.surface.set_streaming(false);
        let msg = if self.pending_switch.is_some() {
            "正在切换"
        } else {
            "正在断开"
        };
        self.set_state(Some("stopping"), Some(msg));
        self.rpc.emit("stats", Value::Null);

        let core = self.core.clone();
        let tx = self.tx.clone();
        let rpcs = std::mem::take(&mut self.pending_stop_rpcs);
        thread::spawn(move || {
            let watch = Instant::now();
            let audio_join = thread::spawn(move || {
                if let Some(ref mut p) = player {
                    p.stop_and_join();
                }
            });
            let warning = if let Some(core) = core {
                let warn = if handle != 0 {
                    core.session_detach_preview(handle, hwnd);
                    let rc = core.session_stop(handle);
                    if rc == 0 {
                        None
                    } else {
                        Some(format!("{} ({rc})", core.last_error_message()))
                    }
                } else {
                    None
                };
                let _ = audio_join.join();
                if handle != 0 {
                    core.session_destroy(handle);
                }
                if stop_receiver {
                    core.wireless_receiver_stop();
                }
                warn
            } else {
                let _ = audio_join.join();
                None
            };
            let _ = tx.send(CoreMsg::StopFinished {
                rpc_ids: rpcs,
                wireless,
                stop_receiver,
                elapsed_ms: watch.elapsed().as_millis(),
                warning,
            });
        });
    }

    fn on_stop_finished(
        &mut self,
        mut rpc_ids: Vec<u64>,
        wireless: bool,
        stop_receiver: bool,
        elapsed_ms: u128,
        warning: Option<String>,
    ) {
        rpc_ids.append(&mut self.pending_stop_rpcs);
        self.stopping = false;
        self.busy = false;
        self.active = None;
        self.active_wireless = false;
        self.wireless_stall.reset();
        if stop_receiver {
            self.receiver = false;
            self.ready = false;
            self.wireless_devices.clear();
            self.sync_devices();
        }
        if !wireless {
            let _ = fs::write(
                self.config.logs_dir.join("stop-timing.txt"),
                format!(
                    "USB cleanup ms={elapsed_ms}\r\nResult={}\r\n",
                    warning.as_deref().unwrap_or("OK")
                ),
            );
            self.recovering = recovery::is_pending();
            if self.recovering {
                self.driver_status = "恢复中".to_string();
            }
            if let Some(w) = warning {
                if !self.closing {
                    self.toast("warning", format!("{w} 请重新插拔数据线后重试。"));
                }
            }
        }
        self.next_discovery = Instant::now() + Duration::from_secs(3);
        for id in rpc_ids {
            self.rpc.reply_ok(id, json!(true));
        }

        if let Some((target_udid, switch_rpc)) = self.pending_switch.take() {
            if !self.closing {
                if let Some(target) = self.find_device(&target_udid) {
                    if target.wireless || (!self.needs_support && !recovery::is_pending()) {
                        self.selected_udid = Some(target.udid.clone());
                        self.publish_devices();
                        self.start_session_for(switch_rpc, target);
                        return;
                    }
                    self.selected_udid = None;
                    self.publish_devices();
                    self.refresh_idle_state();
                    self.rpc.reply_err(switch_rpc, "USB 设备正在恢复，请稍后再点击。");
                    return;
                }
                self.selected_udid = None;
                self.publish_devices();
                self.refresh_idle_state();
                self.rpc.reply_err(switch_rpc, "目标设备已断开。");
                return;
            }
        }

        self.selected_udid = None;
        self.publish_devices();
        self.refresh_idle_state();
    }

    fn poll_stream_stats(&mut self) {
        if self.busy || self.closing || self.session == 0 {
            return;
        }
        let Some(core) = self.core.clone() else {
            return;
        };
        let handle = self.session;
        let hwnd = self.surface.hwnd();
        let Ok(current) = core.session_status(handle) else {
            return;
        };
        let output = core.session_video_output_status(handle, hwnd).unwrap_or_default();
        let product = self
            .active
            .as_ref()
            .map(|a| a.product_type.as_str())
            .unwrap_or("");
        let native =
            !self.active_wireless && is_native_resolution(product, current.width, current.height);
        let audio_stats = self.audio.as_ref().map(|a| a.stats());
        let (audio_desc, audio_out) = match audio_stats {
            Some(s) => (
                if s.error.is_some() {
                    "播放异常".to_string()
                } else {
                    s.description
                },
                s.output_name,
            ),
            None => ("—".to_string(), None),
        };
        let decoder_label = match output.decoder_mode {
            1 => "GPU",
            2 => "CPU",
            _ => "—",
        };
        let stats = StreamStatsEvent {
            width: current.width,
            height: current.height,
            fps: (current.fps * 10.0).round() / 10.0,
            decode_ms: (current.decode_ms * 10.0).round() / 10.0,
            decoder: decoder_label.to_string(),
            frames: current.video_frames,
            native,
            audio: audio_desc,
            output: audio_out,
        };
        if let Ok(val) = serde_json::to_value(stats) {
            self.rpc.emit("stats", val);
        }
        if self.active_wireless && self.session != 0 {
            let latest_timestamp = core.session_latest_video_timestamp(handle).unwrap_or(0);
            let now_ms = self.startup_instant.elapsed().as_millis() as u64;
            if self.wireless_stall.observe(
                handle,
                current.state,
                current.width,
                current.height,
                current.video_frames,
                latest_timestamp,
                now_ms,
            ) == StallAction::RefreshPreview
            {
                self.surface.raise();
                core.session_force_preview_refresh(handle);
            }
        }
        if current.state == 4 && self.phase != "streaming" {
            self.set_state(Some("streaming"), Some("投屏中"));
        } else if current.state != 4 && self.phase == "streaming" {
            self.set_state(Some("starting"), Some("等待画面"));
        }
        if current.state == 7
            || current.state == 6
            || (self.active_wireless && current.state == 2)
        {
            let err_text = crate::native_abi::utf16_array_to_string(&current.message);
            self.begin_stop_session(None, false);
            if current.state == 7 && !err_text.is_empty() {
                self.toast("error", err_text);
            }
        }
    }

    fn start_update_check(&mut self, auto_download: bool, manual: bool) {
        if self.update_busy {
            return;
        }
        let repo = self.settings.update_repo.trim().to_string();
        if repo.is_empty() {
            self.update_status = UpdateStatus::idle(APP_VERSION, "");
            if manual {
                self.update_status.message = Some("未配置 GitHub 更新仓库".to_string());
            }
            self.publish_update();
            return;
        }

        self.update_busy = true;
        self.update_cancel.store(false, Ordering::Relaxed);
        self.update_status = UpdateStatus {
            stage: UpdateStage::Checking,
            current_version: APP_VERSION.to_string(),
            latest_version: None,
            release_url: None,
            release_notes: None,
            downloaded_bytes: 0,
            total_bytes: 0,
            apply_on_restart: false,
            repo: repo.clone(),
            message: Some("正在检查更新…".to_string()),
        };
        self.publish_update();

        let tx = self.tx.clone();
        let cancel = Arc::clone(&self.update_cancel);
        let install_dir = self.config.install_dir.clone();
        thread::Builder::new()
            .name("icast-updater".to_string())
            .spawn(move || {
                let paths = UpdatePaths::default_user_paths();
                let transport = WinHttpTransport::new(APP_VERSION);
                let emit = |st: UpdateStatus| {
                    let _ = tx.send(CoreMsg::UpdateProgress(st));
                };

                match icast_updater::check_latest_release(&transport, &repo, APP_VERSION) {
                    Ok(None) => {
                        emit(UpdateStatus {
                            stage: UpdateStage::UpToDate,
                            current_version: APP_VERSION.to_string(),
                            latest_version: Some(APP_VERSION.to_string()),
                            release_url: None,
                            release_notes: None,
                            downloaded_bytes: 0,
                            total_bytes: 0,
                            apply_on_restart: false,
                            repo,
                            message: Some("已是最新版本".to_string()),
                        });
                    }
                    Ok(Some(candidate)) => {
                        if let Some(pending) = load_pending(&paths) {
                            if pending.version == candidate.version {
                                emit(status_from_pending(APP_VERSION, &repo, &pending));
                                return;
                            }
                        }
                        if !auto_download {
                            emit(UpdateStatus {
                                stage: UpdateStage::Available,
                                current_version: APP_VERSION.to_string(),
                                latest_version: Some(candidate.version.clone()),
                                release_url: Some(candidate.release_url.clone()),
                                release_notes: candidate.release_notes.clone(),
                                downloaded_bytes: 0,
                                total_bytes: candidate.zip_size,
                                apply_on_restart: false,
                                repo,
                                message: Some(format!("发现新版本 v{}", candidate.version)),
                            });
                            return;
                        }

                        let mut last_report = Instant::now() - Duration::from_secs(1);
                        let repo_dl = repo.clone();
                        let ver_dl = candidate.version.clone();
                        let url_dl = candidate.release_url.clone();
                        let notes_dl = candidate.release_notes.clone();
                        let stage_res = icast_updater::stage_release(
                            &transport,
                            &paths,
                            &install_dir,
                            &candidate,
                            &cancel,
                            &mut |downloaded, total| {
                                if last_report.elapsed() >= Duration::from_millis(250)
                                    || (total > 0 && downloaded >= total)
                                {
                                    last_report = Instant::now();
                                    emit(UpdateStatus {
                                        stage: UpdateStage::Downloading,
                                        current_version: APP_VERSION.to_string(),
                                        latest_version: Some(ver_dl.clone()),
                                        release_url: Some(url_dl.clone()),
                                        release_notes: notes_dl.clone(),
                                        downloaded_bytes: downloaded,
                                        total_bytes: total,
                                        apply_on_restart: false,
                                        repo: repo_dl.clone(),
                                        message: Some(format!("正在下载 v{ver_dl}…")),
                                    });
                                }
                            },
                        );

                        match stage_res {
                            Ok(pending) => {
                                let mut status = status_from_pending(APP_VERSION, &repo, &pending);
                                status.stage = UpdateStage::Ready;
                                status.message = Some(format!(
                                    "v{} 已下载完成，重启后即可生效",
                                    pending.version
                                ));
                                emit(status);
                            }
                            Err(e) => {
                                emit(UpdateStatus {
                                    stage: UpdateStage::Error,
                                    current_version: APP_VERSION.to_string(),
                                    latest_version: Some(candidate.version),
                                    release_url: Some(candidate.release_url),
                                    release_notes: candidate.release_notes,
                                    downloaded_bytes: 0,
                                    total_bytes: 0,
                                    apply_on_restart: false,
                                    repo,
                                    message: Some(e.to_string()),
                                });
                            }
                        }
                    }
                    Err(e) => {
                        if manual {
                            emit(UpdateStatus {
                                stage: UpdateStage::Error,
                                current_version: APP_VERSION.to_string(),
                                latest_version: None,
                                release_url: None,
                                release_notes: None,
                                downloaded_bytes: 0,
                                total_bytes: 0,
                                apply_on_restart: false,
                                repo,
                                message: Some(e.to_string()),
                            });
                        } else {
                            emit(UpdateStatus::idle(APP_VERSION, repo));
                        }
                    }
                }
            })
            .ok();
    }

    fn shutdown_sync(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.closing_flag.store(true, Ordering::Release);
        self.init_abort.store(true, Ordering::Release);
        self.update_cancel.store(true, Ordering::Relaxed);
        self.pending_switch = None;
        self.wireless_stall.reset();
        let watch = Instant::now();
        let handle = self.session;
        self.session = 0;
        self.active_wireless = false;
        let hwnd = self.surface.hwnd();
        if let Some(mut player) = self.audio.take() {
            player.request_stop();
            player.stop_and_join();
        }
        self.surface.set_streaming(false);
        self.surface.set_media_overlay(false);
        if let Some(proxy) = self.media_proxy.take() {
            proxy.clear_session();
            drop(proxy);
        }
        if let Some(core) = self.core.take() {
            if self.media_active {
                let _ = core.media_cast_request_stop();
                self.media_active = false;
                self.media_label = None;
            }
            if handle != 0 {
                core.session_detach_preview(handle, hwnd);
                let _ = core.session_stop(handle);
                core.session_destroy(handle);
            }
            if self.receiver || self.receiver_starting {
                core.wireless_receiver_stop();
                self.receiver = false;
                self.receiver_starting = false;
            }
            core.shutdown();
        }
        self.save_settings();
        let _ = fs::write(
            self.config.logs_dir.join("close-timing.txt"),
            format!("Kernel shutdown ms={}\r\n", watch.elapsed().as_millis()),
        );
    }
}

fn load_settings(path: &Path) -> AppSettings {
    fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<AppSettings>(&text).ok())
        .map(|mut s| {
            s.volume = s.volume.clamp(0.0, 100.0);
            s.decoder = s.decoder.min(2);
            if airplay::validate_receiver_name(&s.receiver_name).is_err() {
                s.receiver_name = icast_protocol::DEFAULT_RECEIVER_NAME.to_string();
            }
            s
        })
        .unwrap_or_default()
}
