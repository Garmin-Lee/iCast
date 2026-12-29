// SPDX-License-Identifier: GPL-3.0-only
//! Dynamic C ABI 18 bindings for `iPhoneMirror.Core.dll`.

use std::ffi::OsStr;
use std::mem::size_of;
use std::path::Path;

use icast_protocol::DeviceSummary;
use libloading::{Library, Symbol};
use thiserror::Error;

pub const API_VERSION: u32 = 18;
pub const RESULT_OK: i32 = 0;
pub const RESULT_BUFFER_TOO_SMALL: i32 = -3;
pub const RESULT_BACKEND_UNAVAILABLE: i32 = -7;

#[derive(Debug, Error)]
pub enum NativeError {
    #[error("无法加载协议核心 iPhoneMirror.Core.dll: {0}")]
    Load(String),
    #[error(
        "协议核心版本不匹配（期望 ABI {expected}，实际 {actual}），请使用完整的 iCast 文件夹。"
    )]
    ApiMismatch { expected: u32, actual: u32 },
    #[error("{message} ({code})")]
    Core { code: i32, message: String },
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, NativeError>;

#[repr(C)]
#[derive(Clone)]
pub struct DeviceInfo {
    pub size: u32,
    pub version: u32,
    pub device_id: u32,
    pub mux_port: u32,
    pub state: i32,
    pub usb_connected: i32,
    pub pair_record_present: i32,
    pub lockdown_accessible: i32,
    pub udid: [u16; 128],
    pub name: [u16; 128],
    pub product_type: [u16; 64],
    pub os_version: [u16; 32],
    pub connection_type: [u16; 32],
    pub status: [u16; 192],
}

impl Default for DeviceInfo {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            device_id: 0,
            mux_port: 0,
            state: 0,
            usb_connected: 0,
            pair_record_present: 0,
            lockdown_accessible: 0,
            udid: [0; 128],
            name: [0; 128],
            product_type: [0; 64],
            os_version: [0; 32],
            connection_type: [0; 32],
            status: [0; 192],
        }
    }
}

#[repr(C)]
#[derive(Clone)]
pub struct EnvironmentInfo {
    pub size: u32,
    pub version: u32,
    pub service_installed: i32,
    pub service_running: i32,
    pub standard_mux: i32,
    pub capture_mux: i32,
    pub apple_usb_devices: u32,
    pub diagnostic: [u16; 512],
    pub libusb_runtime: i32,
    pub usbdk_backend: i32,
    pub libusb_devices: u32,
    pub libusb_version: [u16; 32],
    pub usbdk_known: i32,
    pub libusb_devices_known: i32,
}

impl Default for EnvironmentInfo {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            service_installed: 0,
            service_running: 0,
            standard_mux: 0,
            capture_mux: 0,
            apple_usb_devices: 0,
            diagnostic: [0; 512],
            libusb_runtime: 0,
            usbdk_backend: 0,
            libusb_devices: 0,
            libusb_version: [0; 32],
            usbdk_known: 0,
            libusb_devices_known: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone)]
pub struct CaptureStatus {
    pub size: u32,
    pub version: u32,
    pub state: i32,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub decode_ms: f64,
    pub video_frames: u64,
    pub audio_packets: u64,
    pub audio_rate: u32,
    pub audio_channels: u32,
    pub failure_kind: i32,
    pub failure_stage: i32,
    pub error_code: i32,
    pub message: [u16; 192],
}

impl Default for CaptureStatus {
    fn default() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            state: 0,
            width: 0,
            height: 0,
            fps: 0.0,
            decode_ms: 0.0,
            video_frames: 0,
            audio_packets: 0,
            audio_rate: 0,
            audio_channels: 0,
            failure_kind: 0,
            failure_stage: 0,
            error_code: 0,
            message: [0; 192],
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CaptureOptions {
    pub size: u32,
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub play_audio: i32,
    pub volume: f32,
    pub reserved: [u32; 5],
}

impl CaptureOptions {
    pub fn for_session(product_type: &str, decoder: u32, play_audio: bool) -> Self {
        let mut opts = Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            width: 0,
            height: 0,
            fps: 0,
            play_audio: if play_audio { 1 } else { 0 },
            volume: 0.0,
            reserved: [0; 5],
        };
        if product_type == "iPhone18,3" {
            opts.reserved[0] = 1206;
            opts.reserved[1] = 2622;
        }
        opts.reserved[3] = decoder;
        opts
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VideoOutputStatus {
    pub size: u32,
    pub version: u32,
    pub monitor_hdr: u32,
    pub source_hdr_known: i32,
    pub source_hdr: i32,
    pub hdr_surface: i32,
    pub hdr_effective: i32,
    pub requested_color: u32,
    pub requested_decoder: u32,
    pub applied_decoder: u32,
    pub switch_state: u32,
    pub decoder_mode: u32,
    pub requested_generation: u64,
    pub applied_generation: u64,
}

impl VideoOutputStatus {
    pub fn new() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            ..Default::default()
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct VideoFrameInfo {
    pub size: u32,
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub pixel_format: u32,
    pub timestamp: i64,
}

impl VideoFrameInfo {
    pub fn new() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            ..Default::default()
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct AudioPacketInfo {
    pub size: u32,
    pub version: u32,
    pub sequence: u64,
    pub sample_rate: u32,
    pub channels: u16,
    pub bits_per_sample: u16,
}

impl AudioPacketInfo {
    pub fn new() -> Self {
        Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            ..Default::default()
        }
    }
}

pub const MAX_MEDIA_URL: usize = 16384;
pub const MEDIA_CAST_FLAG_MUTE_SPECIFIED: u32 = 1;
pub const MEDIA_CAST_FLAG_MUTED: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaCastCommandKind {
    None = 0,
    Play = 1,
    Stop = 2,
    Pause = 3,
    Resume = 4,
    Seek = 5,
    Volume = 6,
}

impl MediaCastCommandKind {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            1 => Self::Play,
            2 => Self::Stop,
            3 => Self::Pause,
            4 => Self::Resume,
            5 => Self::Seek,
            6 => Self::Volume,
            _ => Self::None,
        }
    }
}

#[repr(C)]
pub struct MediaCastRequest {
    pub size: u32,
    pub version: u32,
    pub command_id: u64,
    pub command: u32,
    pub reserved: u32,
    pub duration: f64,
    pub start_position: f64,
    pub volume: f64,
    pub url: [u16; MAX_MEDIA_URL],
}

impl MediaCastRequest {
    pub fn boxed() -> Box<Self> {
        Box::new(Self {
            size: size_of::<Self>() as u32,
            version: API_VERSION,
            command_id: 0,
            command: 0,
            reserved: 0,
            duration: 0.0,
            start_position: 0.0,
            volume: 1.0,
            url: [0; MAX_MEDIA_URL],
        })
    }
}

#[derive(Debug, Clone)]
pub struct MediaCastCommandData {
    pub command_id: u64,
    pub command: MediaCastCommandKind,
    pub flags: u32,
    pub duration: f64,
    pub start_position: f64,
    pub volume: f64,
    pub url: String,
}

pub fn verify_abi_sizes() -> Result<Vec<String>> {
    let expected: [(&str, usize, usize); 8] = [
        ("DeviceInfo", size_of::<DeviceInfo>(), 1184),
        ("EnvironmentInfo", size_of::<EnvironmentInfo>(), 1136),
        ("CaptureStatus", size_of::<CaptureStatus>(), 464),
        ("CaptureOptions", size_of::<CaptureOptions>(), 48),
        ("VideoOutputStatus", size_of::<VideoOutputStatus>(), 64),
        ("VideoFrameInfo", size_of::<VideoFrameInfo>(), 32),
        ("AudioPacketInfo", size_of::<AudioPacketInfo>(), 24),
        ("MediaCastRequest", size_of::<MediaCastRequest>(), 32816),
    ];
    let mut lines = Vec::with_capacity(expected.len());
    for (name, actual, want) in expected {
        if actual != want {
            return Err(NativeError::Other(format!(
                "{name}: ABI mismatch actual={actual} expected={want}"
            )));
        }
        lines.push(format!("{name} = {actual} bytes: PASS"));
    }
    Ok(lines)
}

pub fn utf16_array_to_string(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

pub fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn model_display_name(product: &str) -> String {
    match product {
        "iPhone18,3" => "iPhone 17".to_string(),
        "iPhone18,1" => "iPhone 17 Pro".to_string(),
        "iPhone18,2" => "iPhone 17 Pro Max".to_string(),
        "iPhone18,4" => "iPhone Air".to_string(),
        "iPhone17,3" => "iPhone 16".to_string(),
        "iPhone17,4" => "iPhone 16 Plus".to_string(),
        "iPhone17,1" => "iPhone 16 Pro".to_string(),
        "iPhone17,2" => "iPhone 16 Pro Max".to_string(),
        "iPhone15,4" => "iPhone 15".to_string(),
        "iPhone15,5" => "iPhone 15 Plus".to_string(),
        "iPhone16,1" => "iPhone 15 Pro".to_string(),
        "iPhone16,2" => "iPhone 15 Pro Max".to_string(),
        "" => "iPhone".to_string(),
        other => other.to_string(),
    }
}

pub fn is_native_resolution(product: &str, w: u32, h: u32) -> bool {
    let short = w.min(h);
    let long = w.max(h);
    match product {
        "iPhone18,3" | "iPhone18,1" | "iPhone17,1" => short == 1206 && long == 2622,
        "iPhone18,2" | "iPhone17,2" => short == 1320 && long == 2868,
        "iPhone18,4" => short == 1260 && long == 2736,
        "iPhone17,3" | "iPhone15,4" | "iPhone16,1" => short == 1179 && long == 2556,
        "iPhone17,4" | "iPhone15,5" | "iPhone16,2" => short == 1290 && long == 2796,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredDevice {
    pub udid: String,
    pub name: String,
    pub product_type: String,
    pub os_version: String,
    pub usb_connected: bool,
    pub paired: bool,
    pub wireless: bool,
}

impl DiscoveredDevice {
    pub fn to_summary(&self) -> DeviceSummary {
        DeviceSummary {
            udid: self.udid.clone(),
            name: if self.name.is_empty() {
                "iPhone".to_string()
            } else {
                self.name.clone()
            },
            model: self.product_type.clone(),
            model_name: model_display_name(&self.product_type),
            ios: self.os_version.clone(),
            paired: self.paired,
            wireless: self.wireless,
        }
    }
}

pub struct NativeCore {
    lib: Library,
}

// `iPhoneMirror.Core.dll` serializes internal state with mutexes.
unsafe impl Send for NativeCore {}
unsafe impl Sync for NativeCore {}

impl NativeCore {
    pub fn load(kernel_dir: &Path) -> Result<Self> {
        let dll = kernel_dir.join("iPhoneMirror.Core.dll");
        let lib = unsafe { Library::new(OsStr::new(&dll)) }
            .map_err(|e| NativeError::Load(format!("{} ({e})", dll.display())))?;
        let core = Self { lib };
        let version = core.api_version()?;
        if version != API_VERSION {
            return Err(NativeError::ApiMismatch {
                expected: API_VERSION,
                actual: version,
            });
        }
        Ok(core)
    }

    fn sym<T>(&self, name: &[u8]) -> Result<Symbol<'_, T>> {
        unsafe { self.lib.get::<T>(name) }
            .map_err(|e| NativeError::Load(format!("missing symbol: {e}")))
    }

    pub fn last_error_message(&self) -> String {
        let Ok(func) = self.sym::<unsafe extern "C" fn() -> *const u16>(b"im_last_error\0") else {
            return "协议核心返回错误".to_string();
        };
        let ptr = unsafe { func() };
        if ptr.is_null() {
            return "协议核心返回错误".to_string();
        }
        let mut len = 0usize;
        unsafe {
            while *ptr.add(len) != 0 && len < 1024 {
                len += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }

    pub fn check(&self, code: i32) -> Result<()> {
        if code == RESULT_OK {
            Ok(())
        } else {
            Err(NativeError::Core {
                code,
                message: self.last_error_message(),
            })
        }
    }

    pub fn api_version(&self) -> Result<u32> {
        let func = self.sym::<unsafe extern "C" fn() -> u32>(b"im_api_version\0")?;
        Ok(unsafe { func() })
    }

    pub fn initialize(&self) -> Result<()> {
        let func = self.sym::<unsafe extern "C" fn() -> i32>(b"im_initialize\0")?;
        self.check(unsafe { func() })
    }

    pub fn shutdown(&self) {
        if let Ok(func) = self.sym::<unsafe extern "C" fn()>(b"im_shutdown\0") {
            unsafe { func() };
        }
    }

    pub fn environment(&self) -> Result<EnvironmentInfo> {
        let func =
            self.sym::<unsafe extern "C" fn(*mut EnvironmentInfo) -> i32>(b"im_get_environment\0")?;
        let mut info = EnvironmentInfo::default();
        self.check(unsafe { func(&mut info) })?;
        Ok(info)
    }

    pub fn devices(&self, wireless: bool) -> Result<Vec<DiscoveredDevice>> {
        let refresh_wired = self.sym::<unsafe extern "C" fn(*mut DeviceInfo, *mut u32, i32) -> i32>(
            b"im_refresh_devices_ex\0",
        )?;
        let refresh_wireless = self.sym::<unsafe extern "C" fn(*mut DeviceInfo, *mut u32) -> i32>(
            b"im_refresh_wireless_devices\0",
        )?;

        for _ in 0..3 {
            let mut count = 0u32;
            let rc = unsafe {
                if wireless {
                    refresh_wireless(std::ptr::null_mut(), &mut count)
                } else {
                    refresh_wired(std::ptr::null_mut(), &mut count, 1)
                }
            };
            if rc != RESULT_OK && rc != RESULT_BUFFER_TOO_SMALL {
                self.check(rc)?;
            }
            if count == 0 {
                return Ok(Vec::new());
            }
            if count > 64 {
                return Err(NativeError::Other("设备数量异常。".to_string()));
            }
            let mut items = vec![DeviceInfo::default(); count as usize];
            let rc2 = unsafe {
                if wireless {
                    refresh_wireless(items.as_mut_ptr(), &mut count)
                } else {
                    refresh_wired(items.as_mut_ptr(), &mut count, 1)
                }
            };
            if rc2 == RESULT_BUFFER_TOO_SMALL {
                continue;
            }
            self.check(rc2)?;

            let take = (count as usize).min(items.len());
            let mut found = Vec::with_capacity(take);
            for item in &items[..take] {
                let udid = utf16_array_to_string(&item.udid);
                if udid.is_empty() {
                    continue;
                }
                let is_airplay = udid.starts_with("airplay://");
                if wireless {
                    if !is_airplay {
                        continue;
                    }
                } else if is_airplay || item.usb_connected == 0 {
                    continue;
                }
                found.push(DiscoveredDevice {
                    udid,
                    name: utf16_array_to_string(&item.name),
                    product_type: utf16_array_to_string(&item.product_type),
                    os_version: utf16_array_to_string(&item.os_version),
                    usb_connected: item.usb_connected != 0,
                    paired: item.pair_record_present != 0,
                    wireless: is_airplay,
                });
            }
            return Ok(found);
        }
        Err(NativeError::Other("设备列表已变更，请重试。".to_string()))
    }

    pub fn wireless_receiver_start_ex(
        &self,
        name: &str,
        host_path: &Path,
        width: u32,
        height: u32,
        fps: u32,
    ) -> Result<()> {
        let func = self.sym::<unsafe extern "C" fn(*const u16, *const u16, u32, u32, u32) -> i32>(
            b"im_wireless_receiver_start_ex\0",
        )?;
        let name_w = to_wide_nul(name);
        let host_w = to_wide_nul(&host_path.to_string_lossy());
        self.check(unsafe { func(name_w.as_ptr(), host_w.as_ptr(), width, height, fps) })
    }

    pub fn wireless_receiver_stop(&self) {
        if let Ok(func) = self.sym::<unsafe extern "C" fn()>(b"im_wireless_receiver_stop\0") {
            unsafe { func() };
        }
    }

    pub fn wireless_receiver_status(&self) -> Result<(bool, bool)> {
        let func = self.sym::<unsafe extern "C" fn(*mut i32, *mut i32) -> i32>(
            b"im_wireless_receiver_get_status\0",
        )?;
        let mut running = 0i32;
        let mut ready = 0i32;
        self.check(unsafe { func(&mut running, &mut ready) })?;
        Ok((running != 0, ready != 0))
    }

    pub fn media_cast_get_request(&self) -> Result<Option<MediaCastCommandData>> {
        let func = self.sym::<unsafe extern "C" fn(*mut MediaCastRequest) -> i32>(
            b"im_media_cast_get_request\0",
        )?;
        let mut req = MediaCastRequest::boxed();
        self.check(unsafe { func(&mut *req) })?;
        let kind = MediaCastCommandKind::from_raw(req.command);
        if req.command_id == 0 || kind == MediaCastCommandKind::None {
            return Ok(None);
        }
        Ok(Some(MediaCastCommandData {
            command_id: req.command_id,
            command: kind,
            flags: req.reserved,
            duration: req.duration,
            start_position: req.start_position,
            volume: req.volume,
            url: utf16_array_to_string(&req.url),
        }))
    }

    pub fn media_cast_set_playback_state(
        &self,
        command_id: u64,
        duration: f64,
        position: f64,
        rate: f64,
    ) -> Result<()> {
        let func = self.sym::<unsafe extern "C" fn(u64, f64, f64, f64) -> i32>(
            b"im_media_cast_set_playback_state\0",
        )?;
        self.check(unsafe { func(command_id, duration, position, rate) })
    }

    pub fn media_cast_request_stop(&self) -> Result<()> {
        let func = self.sym::<unsafe extern "C" fn() -> i32>(b"im_media_cast_request_stop\0")?;
        self.check(unsafe { func() })
    }

    pub fn is_libusb0_device_available(&self, udid: &str) -> Result<bool> {
        let func = self.sym::<unsafe extern "C" fn(*const u16, *mut i32) -> i32>(
            b"im_is_libusb0_device_available\0",
        )?;
        let udid_w = to_wide_nul(udid);
        let mut available = 0i32;
        self.check(unsafe { func(udid_w.as_ptr(), &mut available) })?;
        Ok(available != 0)
    }

    pub fn session_create(
        &self,
        wireless: bool,
        udid: &str,
        options: &CaptureOptions,
    ) -> Result<u64> {
        let sym_name: &[u8] = if wireless {
            b"im_wireless_session_create\0"
        } else {
            b"im_session_create\0"
        };
        let func = self.sym::<unsafe extern "C" fn(*const u16, *const CaptureOptions, *mut u64) -> i32>(
            sym_name,
        )?;
        let udid_w = to_wide_nul(udid);
        let mut handle = 0u64;
        self.check(unsafe { func(udid_w.as_ptr(), options, &mut handle) })?;
        Ok(handle)
    }

    pub fn session_stop(&self, handle: u64) -> i32 {
        match self.sym::<unsafe extern "C" fn(u64) -> i32>(b"im_session_stop\0") {
            Ok(func) => unsafe { func(handle) },
            Err(_) => -1,
        }
    }

    pub fn session_destroy(&self, handle: u64) {
        if let Ok(func) = self.sym::<unsafe extern "C" fn(u64)>(b"im_session_destroy\0") {
            unsafe { func(handle) };
        }
    }

    pub fn session_status(&self, handle: u64) -> Result<CaptureStatus> {
        let func = self.sym::<unsafe extern "C" fn(u64, *mut CaptureStatus) -> i32>(
            b"im_session_get_status\0",
        )?;
        let mut status = CaptureStatus::default();
        self.check(unsafe { func(handle, &mut status) })?;
        Ok(status)
    }

    pub fn session_video_output_status(
        &self,
        handle: u64,
        hwnd: isize,
    ) -> Result<VideoOutputStatus> {
        let func = self.sym::<unsafe extern "C" fn(u64, isize, *mut VideoOutputStatus) -> i32>(
            b"im_session_get_video_output_status\0",
        )?;
        let mut status = VideoOutputStatus::new();
        self.check(unsafe { func(handle, hwnd, &mut status) })?;
        Ok(status)
    }

    pub fn session_attach_preview(&self, handle: u64, hwnd: isize) -> Result<()> {
        let func =
            self.sym::<unsafe extern "C" fn(u64, isize) -> i32>(b"im_session_attach_preview\0")?;
        self.check(unsafe { func(handle, hwnd) })
    }

    pub fn session_detach_preview(&self, handle: u64, hwnd: isize) {
        if let Ok(func) =
            self.sym::<unsafe extern "C" fn(u64, isize)>(b"im_session_detach_preview\0")
        {
            unsafe { func(handle, hwnd) };
        }
    }

    pub fn session_force_preview_refresh(&self, handle: u64) {
        if let Ok(func) =
            self.sym::<unsafe extern "C" fn(u64) -> i32>(b"im_session_force_preview_refresh\0")
        {
            let _ = unsafe { func(handle) };
        }
    }

    pub fn session_latest_video_timestamp(&self, handle: u64) -> Result<i64> {
        let func = self.sym::<unsafe extern "C" fn(u64, *mut i64) -> i32>(
            b"im_session_get_latest_video_timestamp\0",
        )?;
        let mut timestamp = 0i64;
        self.check(unsafe { func(handle, &mut timestamp) })?;
        Ok(timestamp)
    }

    pub fn copy_latest_video_frame_bgra(&self, handle: u64) -> Result<(VideoFrameInfo, Vec<u8>)> {
        let func = self.sym::<unsafe extern "C" fn(u64, *mut VideoFrameInfo, *mut u8, *mut u32, u32, u32) -> i32>(
            b"im_session_copy_latest_video_frame\0",
        )?;
        let mut info = VideoFrameInfo::new();
        let mut size = 0u32;
        let rc = unsafe { func(handle, &mut info, std::ptr::null_mut(), &mut size, 0, 0) };
        if rc != RESULT_BUFFER_TOO_SMALL && rc != RESULT_OK {
            self.check(rc)?;
        }
        let mut pixels = Vec::new();
        let mut last_rc = rc;
        for _ in 0..3 {
            if size == 0 || size > 256 * 1024 * 1024 {
                return Err(NativeError::Other("尚无可截图的视频帧。".to_string()));
            }
            pixels.resize(size as usize, 0);
            last_rc = unsafe { func(handle, &mut info, pixels.as_mut_ptr(), &mut size, 0, 0) };
            if last_rc != RESULT_BUFFER_TOO_SMALL {
                break;
            }
        }
        self.check(last_rc)?;
        pixels.truncate(size as usize);
        Ok((info, pixels))
    }

    pub fn copy_next_audio_packet(
        &self,
        handle: u64,
        after_sequence: u64,
        out_buf: &mut [u8],
    ) -> std::result::Result<(i32, AudioPacketInfo, usize), NativeError> {
        let func = self.sym::<unsafe extern "C" fn(u64, u64, *mut AudioPacketInfo, *mut u8, *mut u32) -> i32>(
            b"im_session_copy_next_audio_packet\0",
        )?;
        let mut info = AudioPacketInfo::new();
        let mut size = out_buf.len() as u32;
        let rc = unsafe { func(handle, after_sequence, &mut info, out_buf.as_mut_ptr(), &mut size) };
        Ok((rc, info, size as usize))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abi_struct_sizes_match_v18() {
        let report = verify_abi_sizes().unwrap();
        assert_eq!(report.len(), 8);
    }

    #[test]
    fn native_resolution_detection_covers_models() {
        assert!(is_native_resolution("iPhone18,3", 1206, 2622));
        assert!(is_native_resolution("iPhone18,3", 2622, 1206));
        assert!(is_native_resolution("iPhone17,2", 1320, 2868));
        assert!(!is_native_resolution("iPhone18,3", 1080, 1920));
    }
}
