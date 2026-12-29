# 更新日志

本文件记录 iCast 的显著变更。格式遵循 [Keep a Changelog](https://keepachangelog.com/zh-CN/1.1.0/)，版本号遵循 [语义化版本](https://semver.org/lang/zh-CN/)。

## [Unreleased]

## [1.0.0] - 2026-12-30

首个公开发布版。面向 Windows 10/11 x64，提供 iPhone 有线与无线投屏、视频流播放与兼容模式。

### Added

- QuickTime USB 有线投屏：按设备原始分辨率和最高可用帧率采集画面与系统声音。
- 免 Bonjour 的 AirPlay 无线投屏：使用 Windows DNS-SD；启动软件后自动开启无线广播，有线与无线设备在统一列表中以图标区分，点击对应设备即可投屏或切换，停止投屏后保持广播。
- 视频流与相册视频适配：支持 AirPlay URL 视频流（`/play`）与 DLNA 投屏，内置 HMAC 签名回环媒体代理与 `hls.js` / `mpegts.js` / 原生硬件视频播放，兼容直播流、点播流与局域网 iPhone 相册视频。
- 兼容模式：在设置中开启「兼容模式（仅屏幕镜像）」可屏蔽视频流投屏并关闭 DLNA，适配禁止视频流投屏的应用。
- Tauri 2（WebView2）桌面壳与独立 Rust 无头核心 `icast-core.exe`，二者通过 stdio 行分隔 JSON-RPC 通信。
- D3D11 原生子窗口 GPU 呈现，镜像视频不经过网页管线，支持圆角裁剪、无边框全屏及停滞软刷新。
- 无线视频管线优化：管道缓冲与 NV12 帧池复用、SSE2 I420→NV12 转换、管道忙时原地覆盖最新帧保尾帧、`DXGI_ERROR_WAS_STILL_DRAWING` 呈现重试与进程内窗口裁剪样式。
- 无头命令：`devices`、`diagnostics`、`serve`、`--self-test`、`update`。
- Rust WASAPI 共享模式音频，优先 `IAudioClient3` 最小共享周期，跟随系统默认播放设备热切换；双模防抖动环形缓冲（有线 0 ms 启动预缓冲，无线吸收 Wi-Fi 突发抖动）。
- 停止投屏或关闭软件后，由 `icast-recovery.exe` 在后台恢复 USB 配置。
- 首次有线使用时，仅为当前选中的 Apple USB 父设备引导采集驱动；驱动助手与无线组件强制 SHA-256 校验。
- 原始尺寸 PNG 截图（支持屏幕镜像与视频流）、音量与静音、有线解码选项、无线画质选项。
- GitHub Release 自动检查更新：默认指向 `Garmin-Lee/iCast`，校验 SHA-256 后自动下载，用户可选择立即重启或下次启动时完成替换。
- 构建与验证脚本 `scripts/PrepareRuntime.ps1`、`scripts/Package.ps1`、`scripts/Verify.ps1`。
- 简体中文与英文 README，以及许可、第三方声明和社区规范文件。

### Notes

- 有线模式需要 Apple Mobile Device Support 或 Apple Devices。
- 发行包不重新分发 Apple 专有驱动。
- 软件按 GPL-3.0-only 提供，无担保。

[Unreleased]: https://github.com/Garmin-Lee/iCast/compare/v1.0.0...HEAD
[1.0.0]: https://github.com/Garmin-Lee/iCast/releases/tag/v1.0.0
