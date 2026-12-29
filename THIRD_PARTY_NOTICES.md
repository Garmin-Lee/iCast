# 第三方组件与许可证索引

本文列出 iCast 1.0.0 发行包中实际分发的第三方组件，以及许可证文本在包内的位置。更完整的权属、哈希和对应源码说明见 [NOTICE.md](NOTICE.md)。

发行包根目录布局中，内核运行库位于 `resources/kernel/`。

## iCast 与上游 GPL 组件

| 组件 | 版本 / 标识 | 许可 | 包内位置或说明 |
|---|---|---|---|
| iCast 桌面壳、核心、恢复进程 | 1.0.0 | GPL-3.0-only | 根目录 `LICENSE` |
| iPhoneMirror 原生核心 `iPhoneMirror.Core.dll` | 1.8.3，C ABI 18 | GPL-3.0 | `resources/kernel/iPhoneMirror.Core.dll`；源码归档由 `scripts/PrepareRuntime.ps1` 钉死 |
| iPhoneMirror 驱动助手 `iPhoneMirror.Driver.exe` | 随 1.8.3 运行库 | GPL-3.0 | `resources/kernel/iPhoneMirror.Driver.exe` |
| iPhoneMirror USB 配置助手 | 随 1.8.3 运行库 | GPL-3.0 | `resources/kernel/iPhoneMirror.UsbConfigurationSwitch.exe` |
| iPhoneMirror 无线宿主 `iPhoneMirror.WirelessHost.exe` | 随 1.8.3 运行库 | GPL-3.0 | `resources/kernel/Wireless/iPhoneMirror.WirelessHost.exe` |
| Windows DNS-SD 兼容层 `dnssd.dll` | iPhoneMirror DnsSdShim | GPL-3.0 | `resources/kernel/Wireless/dnssd.dll` |
| PlayFair | 随 AirPlayServer 1.1.2 | GPL-3.0 | `resources/kernel/Wireless/licenses/LICENSE-PLAYFAIR-GPL-3.0.md` |

本仓库对原生核心的修改位于 `native/patches/`，以 GPL-3.0-only 提供。

## 宽松许可与系统组件

| 组件 | 许可 | 包内许可证或说明 |
|---|---|---|
| Tauri 2 | MIT / Apache-2.0 | 见 crate 源码与 https://github.com/tauri-apps/tauri |
| hls.js 1.7.5 | Apache-2.0 | `resources/kernel/licenses/LICENSE-hls.js.txt`（https://github.com/video-dev/hls.js） |
| mpegts.js 1.8.2 | Apache-2.0 | `resources/kernel/licenses/LICENSE-mpegts.js.txt`（https://github.com/xqq/mpegts.js） |
| WebView2 Runtime | Microsoft 系统组件 | 由 Windows 或 Evergreen 安装提供，不随本仓库重新许可 |
| Rust 依赖（`serde`、`windows`、`sha2` 等） | 主要为 MIT / Apache-2.0 | 以各 crate 元数据为准 |
| AirPlayServer 包装层 | MIT | `resources/kernel/Wireless/licenses/LICENSE-MIT.txt` |
| WPF-UI 4.x（仅驱动助手界面） | MIT | `resources/kernel/licenses/WPF-UI-LICENSE.md` |
| Microsoft Fluent System Icons（随 WPF-UI） | MIT | `resources/kernel/licenses/WPF-UI-ThirdPartyNotices.txt` |

## 弱 copyleft 与编解码运行库

| 组件 | 版本 | 许可 | 包内许可证 |
|---|---|---|---|
| libusb | 1.0.29 | LGPL-2.1-or-later | `resources/kernel/licenses/libusb-COPYING.txt` |
| libusb-win32 | 1.2.6.0 | LGPL（驱动载荷另附 GPL/LGPL 文本） | `resources/kernel/licenses/libusb-win32-COPYING-LGPL.txt` |
| FFmpeg 共享库 `avcodec-58.dll`、`avutil-56.dll`、`swresample-3.dll`、`swscale-5.dll` | 4.4.2 | LGPL-2.1-or-later | `resources/kernel/Wireless/licenses/LICENSE-FFMPEG-LGPL-2.1.txt` |
| Fraunhofer FDK AAC | 随 AirPlay 接收库 | Fraunhofer FDK AAC License | `resources/kernel/Wireless/licenses/NOTICE-FDK-AAC.txt` |

FFmpeg 4.4.2 对应源码：https://ffmpeg.org/releases/ffmpeg-4.4.2.tar.xz  

AirPlayServer 1.1.2 源码、哈希与补丁记录：`resources/kernel/Wireless/licenses/SOURCE.md`

FDK-AAC 再分发必须保留完整 `NOTICE-FDK-AAC.txt`，向二进制接收者提供对应源码，且该许可不授予专利。组合分发事实见 `NOTICE.md` 第 3 节。

## Microsoft Visual C++ 运行库

| 文件 | 位置 |
|---|---|
| `msvcp140.dll`、`vcruntime140.dll`、`vcruntime140_1.dll` | `resources/kernel/` 与 `resources/kernel/Wireless/` |

按 Microsoft 可再发行条款以应用本地方式携带：

- https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files
- https://visualstudio.microsoft.com/license-terms/

## 无线运行库哈希清单

启动 AirPlay 前，核心按下列文件校验 SHA-256。DLL 期望值同时记录在 `resources/kernel/Wireless/licenses/SHA256SUMS.txt`。

| 文件 | SHA-256 |
|---|---|
| `iPhoneMirror.WirelessHost.exe` | `6275ad160a6bb112f8e3c6ac1ddf897b443c1811b2db4179c6b8a0fc1c0ef5f5`（由 `native/patches/WirelessHost.cpp` 构建并在编译期绑定校验） |
| `airplay2dll.dll` | `4a534dacac5cd36f9aaa6e016db75db899e0678ffb8b0c191cabf230a2002bd9` |
| `avcodec-58.dll` | `e785b030667c0f4709ba299cb494d405e58bce6e3035d441832d35715fbadc3c` |
| `avutil-56.dll` | `33e0a0a733302bbb09456a6e6c4b5036278f0a6d95a0233ff7edeb33b59ee05d` |
| `dnssd.dll` | `003eeb7ea109df21e62d236e24937971bd9738b6648df81f6effb810524d92bd` |
| `swresample-3.dll` | `bb8defd0517fd12379eddb0b20b0998356bfd36862b6180a9d2315f3e6128117` |
| `swscale-5.dll` | `db405507989aed9915287c79a34fd6421fc7683a98edebcf4ba370a917eef311` |

驱动助手 `iPhoneMirror.Driver.exe` 的 SHA-256：

`87c44380c84268309924c5777e87232b27d249b2f78f351259ef516de8b8ee65`

## 明确不包含

本索引只覆盖 iCast 1.0.0 实际分发的组件。上游 iPhoneMirror 完整发行说明中出现、但未进入本产品包的可选模块，不在此列。

## 商标

QuickTime、AirPlay、iPhone 是 Apple Inc. 的商标。Windows、WebView2 是 Microsoft Corporation 的商标。其他名称归各自权利人所有。
