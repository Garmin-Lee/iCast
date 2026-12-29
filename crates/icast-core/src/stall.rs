// SPDX-License-Identifier: GPL-3.0-only
//! AirPlay 无线投屏预览停滞检测。
//!
//! 手机画面静止时本身就不发新帧，因此这里只做无感软恢复：同一停滞周期触发一次
//! `RefreshPreview`，绝不重启会话。时间由调用方以毫秒传入，便于单测。

/// 无线预览停滞阈值。超过该时间帧时间戳和帧计数都未推进，则请求一次预览刷新。
pub const STALL_THRESHOLD_MS: u64 = 1800;

const STREAMING_STATE: i32 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StallAction {
    None,
    RefreshPreview,
}

#[derive(Debug, Default)]
pub struct WirelessStallTracker {
    handle: u64,
    width: u32,
    height: u32,
    timestamp: i64,
    video_frames: u64,
    last_progress_ms: u64,
    refresh_issued: bool,
    initialized: bool,
}

impl WirelessStallTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn observe(
        &mut self,
        handle: u64,
        state: i32,
        width: u32,
        height: u32,
        video_frames: u64,
        latest_timestamp: i64,
        now_ms: u64,
    ) -> StallAction {
        if handle == 0
            || state != STREAMING_STATE
            || width == 0
            || height == 0
            || video_frames == 0
            || latest_timestamp <= 0
        {
            self.reset();
            return StallAction::None;
        }

        if !self.initialized || self.handle != handle {
            self.handle = handle;
            self.width = width;
            self.height = height;
            self.timestamp = latest_timestamp;
            self.video_frames = video_frames;
            self.last_progress_ms = now_ms;
            self.refresh_issued = false;
            self.initialized = true;
            return StallAction::None;
        }

        if self.width != width || self.height != height {
            self.width = width;
            self.height = height;
            self.timestamp = latest_timestamp;
            self.video_frames = video_frames;
            self.last_progress_ms = now_ms;
            self.refresh_issued = false;
            return StallAction::RefreshPreview;
        }

        if latest_timestamp != self.timestamp || video_frames != self.video_frames {
            self.timestamp = latest_timestamp;
            self.video_frames = video_frames;
            self.last_progress_ms = now_ms;
            self.refresh_issued = false;
            return StallAction::None;
        }

        if !self.refresh_issued
            && now_ms.saturating_sub(self.last_progress_ms) >= STALL_THRESHOLD_MS
        {
            self.refresh_issued = true;
            return StallAction::RefreshPreview;
        }

        StallAction::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn streaming(
        tracker: &mut WirelessStallTracker,
        handle: u64,
        width: u32,
        height: u32,
        frames: u64,
        timestamp: i64,
        now_ms: u64,
    ) -> StallAction {
        tracker.observe(
            handle,
            STREAMING_STATE,
            width,
            height,
            frames,
            timestamp,
            now_ms,
        )
    }

    #[test]
    fn advancing_frames_do_not_refresh() {
        let mut tracker = WirelessStallTracker::new();
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 1, 100, 0),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 2, 200, 500),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 3, 300, 1000),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 4, 400, 2500),
            StallAction::None
        );
    }

    #[test]
    fn stall_after_threshold_refreshes_once() {
        let mut tracker = WirelessStallTracker::new();
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 0),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 1799),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 1800),
            StallAction::RefreshPreview
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 2400),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 5000),
            StallAction::None
        );
    }

    #[test]
    fn progress_after_stall_allows_another_refresh() {
        let mut tracker = WirelessStallTracker::new();
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 0),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 1800),
            StallAction::RefreshPreview
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 9, 900, 1900),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 9, 900, 3699),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 9, 900, 3700),
            StallAction::RefreshPreview
        );
    }

    #[test]
    fn rotation_refreshes_and_resets_stall_cycle() {
        let mut tracker = WirelessStallTracker::new();
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 0),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 1800),
            StallAction::RefreshPreview
        );
        assert_eq!(
            streaming(&mut tracker, 7, 2622, 1206, 8, 800, 1900),
            StallAction::RefreshPreview
        );
        assert_eq!(
            streaming(&mut tracker, 7, 2622, 1206, 8, 800, 2000),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 2622, 1206, 8, 800, 3699),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 2622, 1206, 8, 800, 3700),
            StallAction::RefreshPreview
        );
    }

    #[test]
    fn handle_change_or_stop_resets_tracker() {
        let mut tracker = WirelessStallTracker::new();
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 0),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 7, 1206, 2622, 8, 800, 1800),
            StallAction::RefreshPreview
        );

        assert_eq!(
            streaming(&mut tracker, 9, 1206, 2622, 8, 800, 1900),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 9, 1206, 2622, 8, 800, 3699),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 9, 1206, 2622, 8, 800, 3700),
            StallAction::RefreshPreview
        );

        assert_eq!(
            tracker.observe(9, 2, 1206, 2622, 8, 800, 3800),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 9, 1206, 2622, 8, 800, 3900),
            StallAction::None
        );
        assert_eq!(
            streaming(&mut tracker, 9, 1206, 2622, 8, 800, 5700),
            StallAction::RefreshPreview
        );

        tracker.reset();
        assert_eq!(
            streaming(&mut tracker, 9, 1206, 2622, 8, 800, 5800),
            StallAction::None
        );
        assert_eq!(
            tracker.observe(0, STREAMING_STATE, 1206, 2622, 8, 800, 7600),
            StallAction::None
        );
    }
}
