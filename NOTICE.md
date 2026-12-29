# iCast 开源与法律声明

本文说明 iCast 1.0.0 发行包中实际包含的软件、许可边界和对应源码获取方式。根目录 `LICENSE` 中的 GNU General Public License v3.0 适用于 iCast 原创代码，以及按 GPL 提供的组合作品；它不替换、不缩小、也不重新许可下列第三方组件各自的许可证。

第三方许可证文本随发行包提供，索引见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

## 1. iCast 本体

- 名称：iCast
- 版本：1.0.0
- 许可：GNU General Public License version 3 only（`GPL-3.0-only`）
- 组成：Tauri 2 桌面壳 `iCast.exe`、Rust 无头核心 `icast-core.exe`、USB 恢复与更新替换进程 `icast-recovery.exe`，以及本仓库中的协议、音频、更新与界面源码

iCast 按“原样”提供，不附带任何明示或默示担保，包括但不限于适销性、特定用途适用性和非侵权保证。在适用法律允许的范围内，版权持有人和贡献者不对因使用或无法使用本软件而产生的任何索赔、损害或其他责任负责。完整条款以 `LICENSE` 为准。

iCast **不是** Apple 产品，也未获得 Apple Inc. 的认可、赞助或支持。QuickTime、AirPlay、iPhone、iPad 是 Apple Inc. 的商标。本文使用这些名称，只为说明互操作对象，不表示任何官方关联。有线投屏依赖 Apple 的私有屏幕镜像协议；无线投屏是非官方的兼容 AirPlay 接收实现。

## 2. iPhoneMirror 1.8.3 原生核心与驱动助手

有线采集、H.264 解码、部分无线会话管理和 D3D11 预览来自 iPhoneMirror 1.8.3 的原生核心。发行包中的文件名保持上游 ABI 名称，未改名为 iCast。

| 项目 | 内容 |
|---|---|
| 上游项目 | https://github.com/RayrenSX/iPhoneMirror |
| 钉死版本 | v1.8.3 |
| 运行库压缩包 | `iPhoneMirror-v1.8.3-win-x64.zip` |
| 运行库 SHA-256 | `97C5DED39A9437069CB24FD4EE59FE9775C1EBCF2700E3FD6305C9E424396BF0` |
| 源码归档 | `iPhoneMirror-v1.8.3-source.zip` |
| 源码 SHA-256 | `0E04279CA4A37D5B26CFF1F23D241855AD3CDD22018DEFEAA7CB29440A82C2B4` |
| 原生接口 | C ABI 18（`iPhoneMirror.Core.dll`） |
| 许可 | GNU GPL v3 |

`scripts/PrepareRuntime.ps1` 下载上述归档并校验哈希，然后由 `native/BuildNative.ps1` 应用本仓库补丁并重编核心。当前补丁位于 `native/patches/`，包括：

- `CaptureSession.cpp`
- `CoreApi.cpp`
- `UsbRecoveryHandoff.h`
- `WirelessReceiverHub.cpp`
- `UsbConfigurationRestorePolicy.h`
- `UsbConfigurationRestorePolicyTests.cpp`

这些补丁用于：在关闭核心内部播放后仍向应用交付 PCM；把 libusb 配置恢复交接给 `icast-recovery.exe`；以及维持无线接收宿主与核心之间的命名管道会话。补丁代码以 GPL-3.0-only 提供。iCast 不主张对上游组件的原创作者身份。

驱动助手 `iPhoneMirror.Driver.exe` 来自同一钉死运行库，SHA-256 为：

`87C44380C84268309924C5777E87232B27D249B2F78F351259EF516DE8B8EE65`

加载前会核对该哈希。助手界面内嵌 WPF-UI（MIT）及 Microsoft Fluent System Icons（MIT），对应文本位于发行包 `resources/kernel/licenses/WPF-UI-LICENSE.md` 与 `resources/kernel/licenses/WPF-UI-ThirdPartyNotices.txt`。WPF-UI 只用于该驱动助手，不用于 iCast 桌面主界面。

驱动助手可能安装 libusb-win32 1.2.6.0 的用户态库和内核过滤驱动。相关许可见第 5 节。Apple USB 驱动和 Apple Mobile Device Service 由用户从 Apple 官方渠道安装，见第 8 节。

## 3. AirPlay 无线接收运行库

无线模式启动独立进程 `iPhoneMirror.WirelessHost.exe`，由其加载 AirPlay 接收与解码库，再通过命名管道把已解码的视频帧和 PCM 音频交给 GPL 许可的核心。iCast 桌面壳和 `icast-core.exe` 不把接收库链接进自身进程。

| 项目 | 内容 |
|---|---|
| 宿主 | `iPhoneMirror.WirelessHost.exe` |
| 宿主 SHA-256 | `9D2CB0FFD211ABC6175DE3A3BCEBF3C8C7EEA0F3A69EC02996FA8C0359376CA2` |
| 接收库来源 | AirPlayServer 1.1.2，commit `34ba6cfd49b2432cf30e89913d66decb775763e4` |
| 上游项目 | https://github.com/xenos1337/AirPlayServer |
| 上游发布产物 SHA-256 | `633838f0334ca876ac4a27fbffc7fe359949783fb6f9bdd5f00f25d2f6641d61` |
| 对应源码 | https://github.com/xenos1337/AirPlayServer/archive/refs/tags/v1.1.2.zip |

发行包中的无线 DLL 哈希以 `resources/kernel/Wireless/licenses/SHA256SUMS.txt` 为准，启动接收前逐文件校验。当前钉死值包括：

| 文件 | SHA-256 |
|---|---|
| `airplay2dll.dll` | `4a534dacac5cd36f9aaa6e016db75db899e0678ffb8b0c191cabf230a2002bd9` |
| `avcodec-58.dll` | `e785b030667c0f4709ba299cb494d405e58bce6e3035d441832d35715fbadc3c` |
| `avutil-56.dll` | `33e0a0a733302bbb09456a6e6c4b5036278f0a6d95a0233ff7edeb33b59ee05d` |
| `dnssd.dll` | `003eeb7ea109df21e62d236e24937971bd9738b6648df81f6effb810524d92bd` |
| `swresample-3.dll` | `bb8defd0517fd12379eddb0b20b0998356bfd36862b6180a9d2315f3e6128117` |
| `swscale-5.dll` | `db405507989aed9915287c79a34fd6421fc7683a98edebcf4ba370a917eef311` |

接收运行库包含或衍生自：

- **AirPlayServer 包装层**：MIT，文本见 `resources/kernel/Wireless/licenses/LICENSE-MIT.txt`
- **PlayFair**：GPL-3.0，文本见 `resources/kernel/Wireless/licenses/LICENSE-PLAYFAIR-GPL-3.0.md`
- **FFmpeg 4.4.2**（`avcodec-58.dll`、`avutil-56.dll`、`swresample-3.dll`、`swscale-5.dll`）：LGPL-2.1-or-later，文本见 `resources/kernel/Wireless/licenses/LICENSE-FFMPEG-LGPL-2.1.txt`。这些库以动态库形式随无线宿主分发。对应源码：https://ffmpeg.org/releases/ffmpeg-4.4.2.tar.xz
- **Fraunhofer FDK AAC**：自定义 Fraunhofer FDK AAC 许可，完整文本必须保留，见 `resources/kernel/Wireless/licenses/NOTICE-FDK-AAC.txt`

`dnssd.dll` 是 iPhoneMirror 提供的 Windows DNS-SD 兼容层，基于 Windows 10 及更高版本的 DNS API，使 AirPlay 发现不必安装 Apple Bonjour。该兼容层按 iPhoneMirror 的 GPL-3.0 提供。

AirPlay 是 Apple 协议与商标。本接收实现是非官方兼容实现。

### FDK-AAC 与 GPL 组合分发的事实说明

Fraunhofer FDK AAC 许可要求：

1. 以源码或二进制再分发时，保留完整许可文本；
2. 向二进制接收者免费提供 FDK AAC 编解码库及其修改的完整对应源码；
3. 未经事先书面许可，不得使用 Fraunhofer 名义为衍生产品背书或促销；
4. 该软件许可**不授予**任何专利许可，包括 Fraunhofer 持有的专利；使用该编解码实现仍需自行确认是否具备相应专利授权；
5. 修改版本必须带有显著修改声明。

FDK-AAC 许可含有 GPL 本身没有的附加条件。自由软件基金会及部分发行版因此认为它与 GPL 不兼容。iCast 发行包仍按上游 iPhoneMirror 1.8.3 的既有组合，把 GPL 许可的无线宿主、PlayFair 实现与使用 FDK-AAC 的屏幕镜像 AAC-ELD 解码路径一并分发。本声明不把 FDK-AAC 重新许可为 GPL，也不主张该组合已经消除许可冲突。接收者需要同时遵守 GPL 与 FDK-AAC 许可文本中的义务。进程隔离（独立 `WirelessHost` 子进程加命名管道）是实现事实，不构成对上述许可问题的豁免结论。

若你再分发本发行包，必须一并提供 `NOTICE-FDK-AAC.txt` 全文，并保证接收者能够获得对应源码。

## 4. 桌面壳、系统组件与 Rust 依赖

- **Tauri 2** 及本仓库使用的相关 crate：MIT 或 Apache-2.0。源码与许可见 https://github.com/tauri-apps/tauri
- **hls.js 1.7.5** 与 **mpegts.js 1.8.2**：Apache-2.0，静态打包在桌面前端中用于播放无线投屏视频流，许可文本随包附在 `resources/kernel/licenses/`。
- **WebView2 Runtime**：Microsoft Edge WebView2，属于 Windows 系统组件或由用户安装的 Evergreen 运行时，不作为 iCast 源码的一部分重新许可。
- **Rust 依赖生态**（如 `serde`、`windows`、`sha2` 等）：以各 crate 声明的 MIT 或 Apache-2.0 为主。完整列表以构建时的 `Cargo.lock` 与 crate 元数据为准。

这些组件的宽松许可不改变 iCast 组合作品作为整体按 GPL-3.0-only 分发的事实。

## 5. libusb 1.0.29 与 libusb-win32 1.2.6.0

| 组件 | 用途 | 许可 |
|---|---|---|
| libusb 1.0.29（`libusb-1.0.dll`） | 原生核心的可选 USB 传输 | GNU LGPL 2.1 or later |
| libusb-win32 1.2.6.0（`libusb0.dll`、过滤驱动与安装工具） | 有线采集所需的用户态库和按设备过滤驱动 | LGPL（动态导入库为 LGPLv3；驱动载荷同时附带 GPL/LGPL 文本） |

许可见：

- `resources/kernel/licenses/libusb-COPYING.txt`
- `resources/kernel/licenses/libusb-win32-COPYING-LGPL.txt`

上游项目：

- https://github.com/libusb/libusb
- https://github.com/mcuee/libusb-win32

iCast 动态使用这些库。再分发时须保留上述许可，并允许接收者替换 LGPL 库。

## 6. Microsoft Visual C++ 运行库

发行包在应用目录和 `Wireless` 目录中附带 x64 的 `msvcp140.dll`、`vcruntime140.dll`、`vcruntime140_1.dll`，以便干净的 Windows 环境加载 libusb 与无线运行库。这些文件按 Microsoft Visual C++ 可再发行条款以应用本地方式携带，不因 iCast 的 GPL 而被重新许可。

- 部署说明：https://learn.microsoft.com/cpp/windows/redistributing-visual-cpp-files
- 许可条款：https://visualstudio.microsoft.com/license-terms/

## 7. 本发行包不包含的内容

iCast 1.0.0 发行包不包含、也不再分发与当前架构无关的旧组件。构建与声明只覆盖上文列出的实际文件。

## 8. Apple 专有软件

iCast **不**重新分发 Apple 专有驱动包、Apple Mobile Device Support 安装程序、iTunes 或 Apple Devices。有线投屏所需的 Apple USB 驱动与配对服务须由用户自行安装：

- Microsoft Store 中的 Apple Devices；或
- Apple 提供的、含 Apple Mobile Device Support 的桌面组件。

缺少这些组件时，无线模式仍可使用。

## 9. 对应源码

按 GPL-3.0 分发二进制时，对应源码可通过以下途径获得：

1. **本仓库源码**：与发行版本对应的完整 iCast 源码树，包括 Rust 工作区、Tauri 前端、`native/patches/` 和构建脚本。
2. **钉死的上游归档**：`scripts/PrepareRuntime.ps1` 按 SHA-256 获取  
   - https://github.com/RayrenSX/iPhoneMirror/releases/download/v1.8.3/iPhoneMirror-v1.8.3-win-x64.zip  
   - https://codeload.github.com/RayrenSX/iPhoneMirror/zip/refs/tags/v1.8.3
3. **AirPlayServer 1.1.2 源码**：https://github.com/xenos1337/AirPlayServer/archive/refs/tags/v1.1.2.zip  
   以及 `resources/kernel/Wireless/licenses/SOURCE.md` 中记录的补丁与哈希。
4. **FFmpeg 4.4.2 源码**：https://ffmpeg.org/releases/ffmpeg-4.4.2.tar.xz
5. **FDK-AAC 对应源码**：随 AirPlayServer 1.1.2 对应源码及无线接收实现一并提供；再分发者必须保证二进制接收者可以免费获得该源码。

若你从第三方获得二进制包，应同时获得与该版本匹配的源码或有效的书面获取要约。源码获取地址以官方仓库 `https://github.com/Garmin-Lee/iCast` 的对应 tag 与 Release 附件为准。

## 10. 无担保

上述所有组件均按各自许可“原样”提供。iCast 维护者不对上游库、Apple 协议变化、驱动安装结果或第三方再分发行为承担责任。
