// SPDX-License-Identifier: GPL-3.0-only
//! Shared-mode event-driven WASAPI renderer that always follows the default multimedia device.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use windows::core::{implement, Interface, PCWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::{CloseHandle, HANDLE, S_OK, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, IAudioClient, IAudioClient3, IAudioRenderClient, IMMDevice,
    IMMDeviceEnumerator, IMMNotificationClient, IMMNotificationClient_Impl, MMDeviceEnumerator,
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_EVENTCALLBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, DEVICE_STATE,
    DEVICE_STATE_ACTIVE, EDataFlow, ERole, WAVEFORMATEX, WAVE_FORMAT_PCM,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
    COINIT_MULTITHREADED, STGM_READ,
};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    CreateWaitableTimerExW, SetWaitableTimer, WaitForMultipleObjects, WaitForSingleObject,
    CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS,
};
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;

use crate::audio_math::apply_gain_and_fade;
use crate::jitter::{AudioBufferingMode, PcmJitterController};
use crate::{AudioStats, PacketFetch};

const AUDCLNT_E_DEVICE_INVALIDATED: i32 = 0x88890004u32 as i32;
const MAX_PACKET_BYTES: usize = 1024 * 1024;

struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    fn enter() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        Self {
            should_uninit: hr.is_ok(),
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

struct HandleGuard(HANDLE);

impl HandleGuard {
    fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    fn get(&self) -> HANDLE {
        self.0
    }
}

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

struct MmcssGuard {
    handle: Option<HANDLE>,
}

impl MmcssGuard {
    fn enter_pro_audio() -> Self {
        let mut task_index = 0u32;
        let name: Vec<u16> = "Pro Audio\0".encode_utf16().collect();
        match unsafe { AvSetMmThreadCharacteristicsW(PCWSTR(name.as_ptr()), &mut task_index) } {
            Ok(handle) => Self {
                handle: Some(handle),
            },
            Err(_) => Self { handle: None },
        }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            unsafe {
                let _ = AvRevertMmThreadCharacteristics(handle);
            }
        }
    }
}

struct PacketWaiter {
    timer: Option<HANDLE>,
}

impl PacketWaiter {
    fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(
                None,
                PCWSTR::null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                TIMER_ALL_ACCESS.0,
            )
        }
        .ok();
        Self { timer }
    }

    fn wait(&self) {
        if let Some(timer) = self.timer {
            let due = -10_000i64;
            let armed = unsafe {
                SetWaitableTimer(timer, &due, 0, None, None, false).is_ok()
                    && WaitForSingleObject(timer, 20) != WAIT_TIMEOUT
            };
            if armed {
                return;
            }
        }
        thread::sleep(std::time::Duration::from_millis(1));
    }
}

impl Drop for PacketWaiter {
    fn drop(&mut self) {
        if let Some(timer) = self.timer.take() {
            unsafe {
                let _ = CloseHandle(timer);
            }
        }
    }
}

struct SharedState {
    mode: AudioBufferingMode,
    log_dir: PathBuf,
    stop: AtomicBool,
    reopen: AtomicBool,
    volume_bits: AtomicU32,
    mute: AtomicBool,
    sample_rate: AtomicU32,
    channels: AtomicU32,
    submitted_frames: AtomicU64,
    packets: AtomicU64,
    sequence_gaps: AtomicU64,
    malformed_packets: AtomicU64,
    device_switches: AtomicU64,
    engine_buffer_bits: AtomicU64,
    started: Instant,
    error: Mutex<Option<String>>,
    output_name: Mutex<Option<String>>,
    wasapi_path: Mutex<String>,
    endpoint_id: Mutex<String>,
    controller: Mutex<Option<Arc<PcmJitterController>>>,
    format_ready: Condvar,
    format_lock: Mutex<bool>,
}

impl SharedState {
    fn now_ms(&self) -> f64 {
        self.started.elapsed().as_secs_f64() * 1000.0
    }

    fn set_error(&self, message: String) {
        let mut error = self.error.lock().unwrap_or_else(|e| e.into_inner());
        if error.is_none() {
            *error = Some(message);
        }
        self.stop.store(true, Ordering::SeqCst);
        self.format_ready.notify_all();
    }

    fn target_gain(&self) -> f32 {
        if self.mute.load(Ordering::Relaxed) {
            return 0.0;
        }
        let percent = f32::from_bits(self.volume_bits.load(Ordering::Relaxed));
        let gain = (percent / 100.0).clamp(0.0, 1.0);
        gain * gain
    }

    fn controller(&self) -> Option<Arc<PcmJitterController>> {
        self.controller
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

#[implement(IMMNotificationClient)]
struct DeviceWatcher {
    reopen: Arc<AtomicBool>,
    endpoint_id: Arc<Mutex<String>>,
}

impl DeviceWatcher {
    fn current_id(&self) -> String {
        self.endpoint_id
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn mark_reopen_if_current(&self, device_id: &PCWSTR) {
        let current = self.current_id();
        if current.is_empty() {
            return;
        }
        if pcwstr_eq_ignore_case(device_id, &current) {
            self.reopen.store(true, Ordering::SeqCst);
        }
    }
}

impl IMMNotificationClient_Impl for DeviceWatcher_Impl {
    fn OnDeviceStateChanged(
        &self,
        pwstrdeviceid: &PCWSTR,
        dwnewstate: DEVICE_STATE,
    ) -> windows::core::Result<()> {
        if dwnewstate != DEVICE_STATE_ACTIVE {
            self.mark_reopen_if_current(pwstrdeviceid);
        }
        Ok(())
    }

    fn OnDeviceAdded(&self, _pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        Ok(())
    }

    fn OnDeviceRemoved(&self, pwstrdeviceid: &PCWSTR) -> windows::core::Result<()> {
        self.mark_reopen_if_current(pwstrdeviceid);
        Ok(())
    }

    fn OnDefaultDeviceChanged(
        &self,
        flow: EDataFlow,
        role: ERole,
        pwstrdefaultdeviceid: &PCWSTR,
    ) -> windows::core::Result<()> {
        if flow == eRender && role == eMultimedia {
            let current = self.current_id();
            if current.is_empty() || !pcwstr_eq_ignore_case(pwstrdefaultdeviceid, &current) {
                self.reopen.store(true, Ordering::SeqCst);
            }
        }
        Ok(())
    }

    fn OnPropertyValueChanged(
        &self,
        _pwstrdeviceid: &PCWSTR,
        _key: &PROPERTYKEY,
    ) -> windows::core::Result<()> {
        Ok(())
    }
}

fn pcwstr_eq_ignore_case(value: &PCWSTR, other: &str) -> bool {
    if value.is_null() {
        return other.is_empty();
    }
    match unsafe { value.to_string() } {
        Ok(text) => text.eq_ignore_ascii_case(other),
        Err(_) => false,
    }
}

fn pwstr_to_string_and_free(value: windows::core::PWSTR) -> String {
    let text = if value.is_null() {
        String::new()
    } else {
        unsafe { value.to_string().unwrap_or_default() }
    };
    if !value.is_null() {
        unsafe { CoTaskMemFree(Some(value.0 as *const _)) };
    }
    text
}

fn friendly_name(device: &IMMDevice) -> Option<String> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ).ok()?;
        let value = store.GetValue(&PKEY_Device_FriendlyName).ok()?;
        let name = value.to_string();
        if name.is_empty() {
            None
        } else {
            Some(name)
        }
    }
}

pub fn default_output_device_name() -> Option<String> {
    let _com = ComGuard::enter();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(std::ptr::from_ref(&MMDeviceEnumerator), None, CLSCTX_ALL).ok()?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        friendly_name(&device)
    }
}

fn make_wave_format(sample_rate: u32, channels: u16) -> WAVEFORMATEX {
    let block_align = channels.saturating_mul(2);
    WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16,
        nChannels: channels,
        nSamplesPerSec: sample_rate,
        nAvgBytesPerSec: sample_rate.saturating_mul(block_align as u32),
        nBlockAlign: block_align,
        wBitsPerSample: 16,
        cbSize: 0,
    }
}

struct EndpointSession {
    client: IAudioClient,
    render: IAudioRenderClient,
    buffer_frames: u32,
    path: &'static str,
    device_id: String,
    device_name: String,
}

fn open_default_endpoint(sample_rate: u32, channels: u16, render_event: HANDLE) -> windows::core::Result<EndpointSession> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(std::ptr::from_ref(&MMDeviceEnumerator), None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia)?;
        let device_id = pwstr_to_string_and_free(device.GetId()?);
        let device_name = friendly_name(&device).unwrap_or_else(|| device_id.clone());
        let wave = make_wave_format(sample_rate, channels);

        let mut client3_path = false;
        let mut client: Option<IAudioClient> = None;
        if let Ok(client3) = device.Activate::<IAudioClient3>(CLSCTX_ALL, None) {
            let mut closest: *mut WAVEFORMATEX = std::ptr::null_mut();
            let support = client3.IsFormatSupported(
                AUDCLNT_SHAREMODE_SHARED,
                &wave,
                Some(&mut closest),
            );
            if !closest.is_null() {
                CoTaskMemFree(Some(closest as *const _));
            }
            if support == S_OK {
                let mut default_period = 0u32;
                let mut fundamental = 0u32;
                let mut min_period = 0u32;
                let mut max_period = 0u32;
                if client3
                    .GetSharedModeEnginePeriod(
                        &wave,
                        &mut default_period,
                        &mut fundamental,
                        &mut min_period,
                        &mut max_period,
                    )
                    .is_ok()
                    && min_period > 0
                    && client3
                        .InitializeSharedAudioStream(
                            AUDCLNT_STREAMFLAGS_EVENTCALLBACK,
                            min_period,
                            &wave,
                            None,
                        )
                        .is_ok()
                {
                    client = Some(client3.cast()?);
                    client3_path = true;
                }
            }
        }

        let client = if let Some(client) = client {
            client
        } else {
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
            let flags = AUDCLNT_STREAMFLAGS_EVENTCALLBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            client.Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 0, 0, &wave, None)?;
            client
        };

        client.SetEventHandle(render_event)?;
        let buffer_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        Ok(EndpointSession {
            client,
            render,
            buffer_frames,
            path: if client3_path {
                "IAudioClient3"
            } else {
                "autoconvert"
            },
            device_id,
            device_name,
        })
    }
}

fn write_available(
    session: &EndpointSession,
    controller: &PcmJitterController,
    now_ms: f64,
    gain: &mut f32,
    target_gain: f32,
    scratch: &mut [u8],
) -> windows::core::Result<bool> {
    unsafe {
        let padding = session.client.GetCurrentPadding()?;
        if padding >= session.buffer_frames {
            return Ok(false);
        }
        let available = session.buffer_frames - padding;
        let bytes = available as usize * controller.block_align();
        if scratch.len() < bytes {
            return Ok(false);
        }
        let dest = session.render.GetBuffer(available)?;
        let result = controller.read(&mut scratch[..bytes], now_ms);
        if result.reset_gain {
            *gain = 0.0;
        }
        *gain = apply_gain_and_fade(
            &mut scratch[..bytes],
            controller.channels(),
            controller.sample_rate(),
            *gain,
            target_gain,
            result.valid_bytes,
        );
        std::ptr::copy_nonoverlapping(scratch.as_ptr(), dest, bytes);
        let flags = if result.valid_bytes == 0 {
            AUDCLNT_BUFFERFLAGS_SILENT.0 as u32
        } else {
            0
        };
        session.render.ReleaseBuffer(available, flags)?;
        Ok(result.valid_bytes < bytes)
    }
}

fn write_playback_log(state: &SharedState) {
    let now_ms = state.now_ms();
    let controller = state.controller();
    let metrics = controller.as_ref().map(|c| c.metrics(now_ms));
    let output = state
        .output_name
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| "none".to_string());
    let path = state
        .wasapi_path
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let error = state
        .error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_else(|| "none".to_string());
    let rate = state.sample_rate.load(Ordering::Relaxed);
    let channels = state.channels.load(Ordering::Relaxed);
    let startup = metrics.map(|m| m.startup_prebuffer_ms).unwrap_or(0.0);
    let high_water = metrics.map(|m| m.high_water_ms).unwrap_or(0.0);
    let trim_target = metrics.map(|m| m.trim_target_ms).unwrap_or(0.0);
    let packet_ms_max = metrics.map(|m| m.packet_ms_max).unwrap_or(0.0);
    let engine_buffer_ms = f64::from_bits(state.engine_buffer_bits.load(Ordering::Relaxed));
    let maximum_queue_ms = metrics.map(|m| m.maximum_queue_ms).unwrap_or(0.0);
    let queue_catchups = metrics.map(|m| m.queue_catchups).unwrap_or(0);
    let trim_dropped_frames = metrics.map(|m| m.trim_dropped_frames).unwrap_or(0);
    let full_clears = metrics.map(|m| m.full_clears).unwrap_or(0);
    let pause_holds = metrics.map(|m| m.pause_holds).unwrap_or(0);
    let body = format!(
        "WASAPI shared event-driven PCM playback\r\n\
buffering_mode={}\r\n\
output={}\r\n\
wasapi_path={}\r\n\
rate={}\r\n\
channels={}\r\n\
startup_prebuffer_ms={:.2}\r\n\
high_water_ms={:.2}\r\n\
trim_target_ms={:.2}\r\n\
packet_ms_max={:.2}\r\n\
engine_buffer_ms={:.2}\r\n\
maximum_queue_ms={:.2}\r\n\
queue_catchups={}\r\n\
trim_dropped_frames={}\r\n\
full_clears={}\r\n\
pause_holds={}\r\n\
default_device_switches={}\r\n\
seconds={:.2}\r\n\
packets={}\r\n\
submitted_frames={}\r\n\
sequence_gaps={}\r\n\
malformed_packets={}\r\n\
read_underflows={}\r\n\
error={}\r\n",
        state.mode,
        output,
        if path.is_empty() { "none" } else { &path },
        rate,
        channels,
        startup,
        high_water,
        trim_target,
        packet_ms_max,
        engine_buffer_ms,
        maximum_queue_ms,
        queue_catchups,
        trim_dropped_frames,
        full_clears,
        pause_holds,
        state.device_switches.load(Ordering::Relaxed),
        state.started.elapsed().as_secs_f64(),
        state.packets.load(Ordering::Relaxed),
        state.submitted_frames.load(Ordering::Relaxed),
        state.sequence_gaps.load(Ordering::Relaxed),
        state.malformed_packets.load(Ordering::Relaxed),
        metrics.map(|m| m.read_underflows).unwrap_or(0),
        error
    );
    let _ = fs::create_dir_all(&state.log_dir);
    let _ = fs::write(state.log_dir.join("audio-playback.txt"), body);
}

fn fetch_loop<F>(state: Arc<SharedState>, mut fetcher: F)
where
    F: FnMut(u64, &mut [u8]) -> PacketFetch,
{
    let waiter = PacketWaiter::new();
    let mut sequence = 0u64;
    let mut packet = vec![0u8; 65536];
    while !state.stop.load(Ordering::SeqCst) {
        for _ in 0..128 {
            if state.stop.load(Ordering::SeqCst) {
                break;
            }
            match fetcher(sequence, &mut packet) {
                PacketFetch::Empty => break,
                PacketFetch::BufferTooSmall(needed) => {
                    if needed == 0 || needed > MAX_PACKET_BYTES {
                        state.set_error("音频包过大。".to_string());
                        return;
                    }
                    packet.resize(needed, 0);
                }
                PacketFetch::Error(message) => {
                    state.set_error(message);
                    return;
                }
                PacketFetch::Packet { header, len } => {
                    if len > packet.len() {
                        state.malformed_packets.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    if header.bits_per_sample != 16
                        || header.channels < 1
                        || header.channels > 8
                        || header.sample_rate < 8000
                        || header.sample_rate > 192000
                    {
                        state.set_error("不支持当前音频格式。".to_string());
                        return;
                    }
                    let current_rate = state.sample_rate.load(Ordering::SeqCst);
                    if current_rate == 0 {
                        state.sample_rate.store(header.sample_rate, Ordering::SeqCst);
                        state
                            .channels
                            .store(header.channels as u32, Ordering::SeqCst);
                        let endpoint_ms =
                            f64::from_bits(state.engine_buffer_bits.load(Ordering::Relaxed));
                        let controller = Arc::new(PcmJitterController::new(
                            header.sample_rate,
                            header.channels as usize,
                            state.mode,
                            endpoint_ms,
                        ));
                        *state
                            .controller
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = Some(controller);
                        *state
                            .format_lock
                            .lock()
                            .unwrap_or_else(|e| e.into_inner()) = true;
                        state.format_ready.notify_all();
                    } else if header.sample_rate != current_rate
                        || header.channels as u32 != state.channels.load(Ordering::SeqCst)
                    {
                        state.set_error("设备音频格式发生变化，请重新连接。".to_string());
                        return;
                    }

                    if sequence != 0 && header.sequence != sequence + 1 {
                        if let Some(controller) = state.controller() {
                            controller.notify_sequence_gap();
                        }
                        state.sequence_gaps.fetch_add(1, Ordering::Relaxed);
                    }
                    sequence = header.sequence;
                    state.packets.fetch_add(1, Ordering::Relaxed);

                    let block_align = header.channels as usize * 2;
                    if len % block_align != 0 {
                        state.malformed_packets.fetch_add(1, Ordering::Relaxed);
                        continue;
                    }
                    if let Some(controller) = state.controller() {
                        controller.enqueue(&packet[..len], state.now_ms());
                        state
                            .submitted_frames
                            .fetch_add((len / block_align) as u64, Ordering::Relaxed);
                    }
                }
            }
        }
        waiter.wait();
    }
}

fn render_loop(state: Arc<SharedState>) {
    let _com = ComGuard::enter();
    let _mmcss = MmcssGuard::enter_pro_audio();

    let render_event = match unsafe { CreateEventW(None, false, false, PCWSTR::null()) } {
        Ok(handle) => HandleGuard::new(handle),
        Err(error) => {
            state.set_error(format!("CreateEvent WASAPI failed: {error}"));
            write_playback_log(&state);
            return;
        }
    };

    let enumerator: Option<IMMDeviceEnumerator> =
        unsafe { CoCreateInstance(std::ptr::from_ref(&MMDeviceEnumerator), None, CLSCTX_ALL).ok() };
    let watcher_reopen = Arc::new(AtomicBool::new(false));
    let watcher_endpoint_id = Arc::new(Mutex::new(String::new()));
    let watcher: IMMNotificationClient = DeviceWatcher {
        reopen: Arc::clone(&watcher_reopen),
        endpoint_id: Arc::clone(&watcher_endpoint_id),
    }
    .into();
    if let Some(enumerator) = enumerator.as_ref() {
        unsafe {
            let _ = enumerator.RegisterEndpointNotificationCallback(&watcher);
        }
    }

    {
        let mut ready = state.format_lock.lock().unwrap_or_else(|e| e.into_inner());
        while !*ready && !state.stop.load(Ordering::SeqCst) {
            ready = state
                .format_ready
                .wait_timeout(ready, std::time::Duration::from_millis(20))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }

    let mut first_open = true;
    while !state.stop.load(Ordering::SeqCst) {
        if watcher_reopen.swap(false, Ordering::SeqCst) {
            state.reopen.store(true, Ordering::SeqCst);
        }
        let sample_rate = state.sample_rate.load(Ordering::SeqCst);
        let channels = state.channels.load(Ordering::SeqCst) as u16;
        if sample_rate == 0 || channels == 0 {
            thread::sleep(std::time::Duration::from_millis(5));
            continue;
        }
        let Some(controller) = state.controller() else {
            thread::sleep(std::time::Duration::from_millis(5));
            continue;
        };

        let session = match open_default_endpoint(sample_rate, channels, render_event.get()) {
            Ok(session) => session,
            Err(error) => {
                if state.stop.load(Ordering::SeqCst) {
                    break;
                }
                let _ = error;
                thread::sleep(std::time::Duration::from_millis(100));
                continue;
            }
        };

        *state
            .endpoint_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = session.device_id.clone();
        *watcher_endpoint_id
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = session.device_id.clone();
        *state
            .output_name
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(session.device_name.clone());
        *state
            .wasapi_path
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = session.path.to_string();

        let engine_buffer_ms = session.buffer_frames as f64 * 1000.0 / sample_rate as f64;
        state
            .engine_buffer_bits
            .store(engine_buffer_ms.to_bits(), Ordering::Relaxed);
        if first_open {
            controller.set_endpoint_buffer_ms(engine_buffer_ms);
            first_open = false;
        } else {
            controller.reset_for_device_switch(engine_buffer_ms);
            state.device_switches.fetch_add(1, Ordering::Relaxed);
        }
        state.reopen.store(false, Ordering::SeqCst);
        watcher_reopen.store(false, Ordering::SeqCst);

        let mut scratch = vec![0u8; session.buffer_frames as usize * controller.block_align()];
        let mut gain = 0.0f32;
        let mut started = false;
        let run_result = (|| -> windows::core::Result<()> {
            unsafe {
                while !state.stop.load(Ordering::SeqCst)
                    && !state.reopen.load(Ordering::SeqCst)
                    && !watcher_reopen.load(Ordering::SeqCst)
                {
                    if controller.ready_to_play(state.now_ms()) {
                        break;
                    }
                    thread::sleep(std::time::Duration::from_millis(1));
                }
                if state.stop.load(Ordering::SeqCst) {
                    return Ok(());
                }
                if state.reopen.load(Ordering::SeqCst) || watcher_reopen.load(Ordering::SeqCst) {
                    return Ok(());
                }
                let _ = write_available(
                    &session,
                    &controller,
                    state.now_ms(),
                    &mut gain,
                    state.target_gain(),
                    &mut scratch,
                )?;
                session.client.Start()?;
                started = true;
                loop {
                    if state.stop.load(Ordering::SeqCst)
                        || state.reopen.load(Ordering::SeqCst)
                        || watcher_reopen.load(Ordering::SeqCst)
                    {
                        break;
                    }
                    let wait = WaitForMultipleObjects(&[render_event.get()], false, 200);
                    if wait == WAIT_OBJECT_0 {
                        let _ = write_available(
                            &session,
                            &controller,
                            state.now_ms(),
                            &mut gain,
                            state.target_gain(),
                            &mut scratch,
                        )?;
                    } else if wait == WAIT_TIMEOUT {
                        continue;
                    } else {
                        break;
                    }
                }
                Ok(())
            }
        })();

        unsafe {
            if started {
                let _ = session.client.Stop();
            }
            let _ = session.client.Reset();
        }

        if let Err(error) = run_result {
            if error.code().0 == AUDCLNT_E_DEVICE_INVALIDATED {
                state.reopen.store(true, Ordering::SeqCst);
            } else if !state.stop.load(Ordering::SeqCst) {
                state.set_error(error.to_string());
                break;
            }
        }
        if state.stop.load(Ordering::SeqCst) {
            break;
        }
        if !(state.reopen.load(Ordering::SeqCst) || watcher_reopen.load(Ordering::SeqCst)) {
            // Unexpected loop exit without stop/reopen: retry the default endpoint.
            state.reopen.store(true, Ordering::SeqCst);
        }
    }

    if let Some(enumerator) = enumerator.as_ref() {
        unsafe {
            let _ = enumerator.UnregisterEndpointNotificationCallback(&watcher);
        }
    }
}

/// Shared-mode WASAPI player. Fetching PCM never blocks the render thread.
pub struct SharedAudioPlayer {
    state: Arc<SharedState>,
    fetch_thread: Option<JoinHandle<()>>,
    render_thread: Option<JoinHandle<()>>,
}

impl SharedAudioPlayer {
    pub fn start<F>(
        mode: AudioBufferingMode,
        log_dir: PathBuf,
        volume_percent: f64,
        mute: bool,
        fetcher: F,
    ) -> Self
    where
        F: FnMut(u64, &mut [u8]) -> PacketFetch + Send + 'static,
    {
        let state = Arc::new(SharedState {
            mode,
            log_dir,
            stop: AtomicBool::new(false),
            reopen: AtomicBool::new(false),
            volume_bits: AtomicU32::new((volume_percent as f32).to_bits()),
            mute: AtomicBool::new(mute),
            sample_rate: AtomicU32::new(0),
            channels: AtomicU32::new(0),
            submitted_frames: AtomicU64::new(0),
            packets: AtomicU64::new(0),
            sequence_gaps: AtomicU64::new(0),
            malformed_packets: AtomicU64::new(0),
            device_switches: AtomicU64::new(0),
            engine_buffer_bits: AtomicU64::new(0.0f64.to_bits()),
            started: Instant::now(),
            error: Mutex::new(None),
            output_name: Mutex::new(None),
            wasapi_path: Mutex::new(String::new()),
            endpoint_id: Mutex::new(String::new()),
            controller: Mutex::new(None),
            format_ready: Condvar::new(),
            format_lock: Mutex::new(false),
        });

        let fetch_state = Arc::clone(&state);
        let fetch_thread = thread::Builder::new()
            .name("icast-audio-fetch".to_string())
            .spawn(move || fetch_loop(fetch_state, fetcher))
            .ok();
        let render_state = Arc::clone(&state);
        let render_thread = thread::Builder::new()
            .name("icast-audio-render".to_string())
            .spawn(move || render_loop(render_state))
            .ok();
        if fetch_thread.is_none() || render_thread.is_none() {
            state.set_error("无法启动音频线程。".to_string());
        }
        Self {
            state,
            fetch_thread,
            render_thread,
        }
    }

    pub fn set_volume(&self, percent: f64, mute: bool) {
        self.state
            .volume_bits
            .store((percent as f32).to_bits(), Ordering::Relaxed);
        self.state.mute.store(mute, Ordering::Relaxed);
    }

    pub fn stats(&self) -> AudioStats {
        let rate = self.state.sample_rate.load(Ordering::Relaxed);
        let channels = self.state.channels.load(Ordering::Relaxed) as u16;
        let output_name = self
            .state
            .output_name
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let error = self
            .state
            .error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let description = if rate == 0 {
            "等待 PCM 音频".to_string()
        } else {
            format!("{:.1} kHz · 共享低延迟输出", rate as f64 / 1000.0)
        };
        AudioStats {
            sample_rate: rate,
            channels,
            output_name,
            error,
            submitted_frames: self.state.submitted_frames.load(Ordering::Relaxed),
            description,
        }
    }

    pub fn request_stop(&self) {
        self.state.stop.store(true, Ordering::SeqCst);
        self.state.format_ready.notify_all();
    }

    pub fn stop_and_join(&mut self) {
        self.request_stop();
        if let Some(handle) = self.fetch_thread.take() {
            let _ = handle.join();
        }
        if let Some(handle) = self.render_thread.take() {
            let _ = handle.join();
        }
        write_playback_log(&self.state);
    }
}

impl Drop for SharedAudioPlayer {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}
