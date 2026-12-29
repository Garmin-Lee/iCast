// SPDX-License-Identifier: GPL-3.0-only
//! Dedicated Win32 child HWND (`iCast.VideoSurface`) embedded into the desktop
//! shell window for zero-copy D3D11 rendering without routing frames through WebView2.

use icast_protocol::SurfaceBounds;

#[cfg(windows)]
mod imp {
    use super::*;
    use std::sync::mpsc;
    use std::thread::{self, JoinHandle};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows::Win32::Graphics::Gdi::{
        CreateRoundRectRgn, GetStockObject, SetWindowRgn, BLACK_BRUSH, HBRUSH, HRGN,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW, IsWindow,
        PostMessageW, PostQuitMessage, RegisterClassExW, SetWindowPos, TranslateMessage, HWND_TOP,
        MSG, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE,
        SWP_SHOWWINDOW, WM_APP, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_CLIPSIBLINGS,
        WS_DISABLED, WS_EX_NOACTIVATE,
    };

    const WM_SURFACE_CMD: u32 = WM_APP + 42;

    enum SurfaceCmd {
        Attach(isize, mpsc::Sender<Result<isize, String>>),
        SetBounds(SurfaceBounds, mpsc::Sender<bool>),
        SetStreaming(bool),
        SetMediaOverlay(bool),
        Raise,
        Shutdown,
    }

    pub struct VideoSurface {
        cmd_tx: mpsc::Sender<SurfaceCmd>,
        wake_hwnd: isize,
        thread: Option<JoinHandle<()>>,
        current_hwnd: std::sync::atomic::AtomicIsize,
    }

    fn wide_nul(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn surface_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    struct SurfaceInner {
        hwnd: HWND,
        parent: HWND,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        radius: i32,
        region_w: i32,
        region_h: i32,
        region_r: i32,
        want_visible: bool,
        streaming: bool,
        media_overlay: bool,
    }

    impl SurfaceInner {
        fn new() -> Self {
            Self {
                hwnd: HWND(std::ptr::null_mut()),
                parent: HWND(std::ptr::null_mut()),
                x: 0,
                y: 0,
                width: 1,
                height: 1,
                radius: 0,
                region_w: -1,
                region_h: -1,
                region_r: -1,
                want_visible: true,
                streaming: false,
                media_overlay: false,
            }
        }

        fn destroy(&mut self) {
            if !self.hwnd.0.is_null() {
                unsafe {
                    if IsWindow(self.hwnd).as_bool() {
                        let _ = DestroyWindow(self.hwnd);
                    }
                }
                self.hwnd = HWND(std::ptr::null_mut());
            }
            self.parent = HWND(std::ptr::null_mut());
            self.region_w = -1;
            self.region_h = -1;
            self.region_r = -1;
        }

        fn attach(&mut self, parent_raw: isize, class_name: &[u16]) -> Result<isize, String> {
            let parent = HWND(parent_raw as *mut std::ffi::c_void);
            if !self.hwnd.0.is_null()
                && self.parent == parent
                && unsafe { IsWindow(self.hwnd).as_bool() }
            {
                self.apply();
                return Ok(self.hwnd.0 as isize);
            }
            self.destroy();
            let module = unsafe { GetModuleHandleW(PCWSTR::null()) }
                .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
            let title = wide_nul("iCast Video Surface");
            let style = WS_CHILD | WS_CLIPSIBLINGS | WS_CLIPCHILDREN | WS_DISABLED;
            let created = unsafe {
                CreateWindowExW(
                    WS_EX_NOACTIVATE,
                    PCWSTR(class_name.as_ptr()),
                    PCWSTR(title.as_ptr()),
                    style,
                    self.x,
                    self.y,
                    self.width,
                    self.height,
                    parent,
                    None,
                    module,
                    None,
                )
            }
            .map_err(|e| format!("无法在界面窗口中创建 GPU 视频表面：{e}"))?;
            self.hwnd = created;
            self.parent = parent;
            self.region_w = -1;
            self.region_h = -1;
            self.region_r = -1;
            self.apply();
            Ok(self.hwnd.0 as isize)
        }

        fn set_bounds(&mut self, bounds: SurfaceBounds) -> bool {
            let new_w = bounds.width.max(1);
            let new_h = bounds.height.max(1);
            let resized = new_w != self.width || new_h != self.height;
            self.x = bounds.x;
            self.y = bounds.y;
            self.width = new_w;
            self.height = new_h;
            self.radius = bounds.radius.max(0);
            self.want_visible = bounds.visible;
            self.apply();
            resized
        }

        fn set_streaming(&mut self, streaming: bool) {
            self.streaming = streaming;
            self.apply();
        }

        fn set_media_overlay(&mut self, active: bool) {
            self.media_overlay = active;
            self.apply();
        }

        fn raise(&mut self) {
            if self.hwnd.0.is_null() {
                return;
            }
            if !(self.streaming
                && self.want_visible
                && !self.media_overlay
                && self.width > 2
                && self.height > 2)
            {
                return;
            }
            unsafe {
                if !IsWindow(self.hwnd).as_bool() {
                    return;
                }
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOP,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
                );
            }
        }

        fn apply(&mut self) {
            if self.hwnd.0.is_null() {
                return;
            }
            unsafe {
                if !IsWindow(self.hwnd).as_bool() {
                    self.hwnd = HWND(std::ptr::null_mut());
                    return;
                }
                if self.width != self.region_w
                    || self.height != self.region_h
                    || self.radius != self.region_r
                {
                    self.region_w = self.width;
                    self.region_h = self.height;
                    self.region_r = self.radius;
                    let rgn = if self.radius > 0 {
                        CreateRoundRectRgn(
                            0,
                            0,
                            self.width + 1,
                            self.height + 1,
                            self.radius * 2,
                            self.radius * 2,
                        )
                    } else {
                        HRGN(std::ptr::null_mut())
                    };
                    SetWindowRgn(self.hwnd, rgn, true);
                }
                let show = self.streaming
                    && self.want_visible
                    && !self.media_overlay
                    && self.width > 2
                    && self.height > 2;
                let flags = SWP_NOACTIVATE
                    | SWP_NOOWNERZORDER
                    | if show { SWP_SHOWWINDOW } else { SWP_HIDEWINDOW };
                let _ = SetWindowPos(
                    self.hwnd,
                    HWND_TOP,
                    self.x,
                    self.y,
                    self.width,
                    self.height,
                    flags,
                );
            }
        }
    }

    impl VideoSurface {
        pub fn new() -> Result<Self, String> {
            let (cmd_tx, cmd_rx) = mpsc::channel::<SurfaceCmd>();
            let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();

            let handle = thread::Builder::new()
                .name("icast-video-surface".to_string())
                .spawn(move || {
                    let class_name = wide_nul("iCast.VideoSurface");
                    let msg_class = wide_nul("iCast.VideoSurface.Pump");
                    let module = match unsafe { GetModuleHandleW(PCWSTR::null()) } {
                        Ok(m) => m,
                        Err(e) => {
                            let _ = ready_tx.send(Err(e.to_string()));
                            return;
                        }
                    };
                    let black = unsafe { HBRUSH(GetStockObject(BLACK_BRUSH).0) };
                    let wc = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(surface_wnd_proc),
                        hInstance: module.into(),
                        hbrBackground: black,
                        lpszClassName: PCWSTR(class_name.as_ptr()),
                        ..Default::default()
                    };
                    unsafe {
                        let _ = RegisterClassExW(&wc);
                    }
                    let pump_wc = WNDCLASSEXW {
                        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                        lpfnWndProc: Some(surface_wnd_proc),
                        hInstance: module.into(),
                        lpszClassName: PCWSTR(msg_class.as_ptr()),
                        ..Default::default()
                    };
                    unsafe {
                        let _ = RegisterClassExW(&pump_wc);
                    }
                    let pump_hwnd = match unsafe {
                        CreateWindowExW(
                            Default::default(),
                            PCWSTR(msg_class.as_ptr()),
                            PCWSTR::null(),
                            Default::default(),
                            0,
                            0,
                            0,
                            0,
                            None,
                            None,
                            module,
                            None,
                        )
                    } {
                        Ok(h) => h,
                        Err(e) => {
                            let _ = ready_tx.send(Err(format!("CreateWindowEx(pump) failed: {e}")));
                            return;
                        }
                    };

                    let _ = ready_tx.send(Ok(pump_hwnd.0 as isize));

                    let mut inner = SurfaceInner::new();
                    let mut msg = MSG::default();
                    while unsafe { GetMessageW(&mut msg, None, 0, 0).as_bool() } {
                        if msg.message == WM_SURFACE_CMD {
                            while let Ok(cmd) = cmd_rx.try_recv() {
                                match cmd {
                                    SurfaceCmd::Attach(parent, reply) => {
                                        let _ = reply.send(inner.attach(parent, &class_name));
                                    }
                                    SurfaceCmd::SetBounds(bounds, reply) => {
                                        let _ = reply.send(inner.set_bounds(bounds));
                                    }
                                    SurfaceCmd::SetStreaming(streaming) => {
                                        inner.set_streaming(streaming);
                                    }
                                    SurfaceCmd::SetMediaOverlay(active) => {
                                        inner.set_media_overlay(active);
                                    }
                                    SurfaceCmd::Raise => {
                                        inner.raise();
                                    }
                                    SurfaceCmd::Shutdown => {
                                        inner.destroy();
                                        unsafe {
                                            let _ = DestroyWindow(pump_hwnd);
                                            PostQuitMessage(0);
                                        }
                                        return;
                                    }
                                }
                            }
                        } else {
                            unsafe {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                        }
                    }
                    inner.destroy();
                })
                .map_err(|e| format!("无法启动视频表面线程：{e}"))?;

            let wake_hwnd = ready_rx
                .recv()
                .map_err(|_| "视频表面线程提前退出".to_string())??;

            Ok(Self {
                cmd_tx,
                wake_hwnd,
                thread: Some(handle),
                current_hwnd: std::sync::atomic::AtomicIsize::new(0),
            })
        }

        fn wake(&self) {
            unsafe {
                let _ = PostMessageW(
                    HWND(self.wake_hwnd as *mut std::ffi::c_void),
                    WM_SURFACE_CMD,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }

        pub fn hwnd(&self) -> isize {
            self.current_hwnd.load(std::sync::atomic::Ordering::Acquire)
        }

        pub fn attach(&self, parent_hwnd: isize) -> Result<isize, String> {
            let (tx, rx) = mpsc::channel();
            self.cmd_tx
                .send(SurfaceCmd::Attach(parent_hwnd, tx))
                .map_err(|_| "视频表面服务已关闭".to_string())?;
            self.wake();
            let created = rx.recv().map_err(|_| "视频表面附着失败".to_string())??;
            self.current_hwnd
                .store(created, std::sync::atomic::Ordering::Release);
            Ok(created)
        }

        pub fn set_bounds(&self, bounds: SurfaceBounds) -> bool {
            let (tx, rx) = mpsc::channel();
            if self.cmd_tx.send(SurfaceCmd::SetBounds(bounds, tx)).is_err() {
                return false;
            }
            self.wake();
            rx.recv().unwrap_or(false)
        }

        pub fn set_streaming(&self, streaming: bool) {
            if self
                .cmd_tx
                .send(SurfaceCmd::SetStreaming(streaming))
                .is_ok()
            {
                self.wake();
            }
        }

        pub fn set_media_overlay(&self, active: bool) {
            if self
                .cmd_tx
                .send(SurfaceCmd::SetMediaOverlay(active))
                .is_ok()
            {
                self.wake();
            }
        }

        pub fn raise(&self) {
            if self.cmd_tx.send(SurfaceCmd::Raise).is_ok() {
                self.wake();
            }
        }
    }

    impl Drop for VideoSurface {
        fn drop(&mut self) {
            let _ = self.cmd_tx.send(SurfaceCmd::Shutdown);
            self.wake();
            if let Some(handle) = self.thread.take() {
                let _ = handle.join();
            }
        }
    }
}

#[cfg(windows)]
pub use imp::VideoSurface;

#[cfg(not(windows))]
pub struct VideoSurface;

#[cfg(not(windows))]
impl VideoSurface {
    pub fn new() -> Result<Self, String> {
        Ok(Self)
    }
    pub fn hwnd(&self) -> isize {
        0
    }
    pub fn attach(&self, _parent_hwnd: isize) -> Result<isize, String> {
        Ok(0)
    }
    pub fn set_bounds(&self, _bounds: SurfaceBounds) -> bool {
        false
    }
    pub fn set_streaming(&self, _streaming: bool) {}
    pub fn set_media_overlay(&self, _active: bool) {}
    pub fn raise(&self) {}
}
