<p align="center">
  <img src="apps/desktop/ui/assets/icon.png" width="96" alt="iCast">
</p>

<h1 align="center">iCast</h1>

<p align="center">
  Windows x64 上的 iPhone 高帧率有线与无线投屏工具。<br>
  QuickTime USB 原始分辨率采集，以及免 Bonjour 的 AirPlay 接收。
</p>

<p align="center"><strong>简体中文</strong> · <a href="README.en.md">English</a></p>

<p align="center">
  <a href="LICENSE"><img alt="GPL-3.0-only" src="https://img.shields.io/badge/license-GPL--3.0--only-3DA639.svg"></a>
  <img alt="Windows 10 and 11 x64" src="https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-0078D4">
  <img alt="Version 1.0.0" src="https://img.shields.io/badge/version-1.0.0-informational">
</p>

> [!IMPORTANT]
> iCast 不是 Apple 产品，也未获得 Apple 认可或支持。QuickTime、AirPlay、iPhone 是 Apple Inc. 的商标，此处仅用于说明兼容性。
> 有线采集使用 Apple 的私有屏幕镜像协议，后续 iOS 版本可能需要适配。
> 当前发布包面向 Windows 10/11 x64。程序尚未进行商业 Authenticode 签名时，Windows 可能显示 SmartScreen 或“未知发布者”提示。

## 项目定位

iCast 1.0.0 把 iPhone 画面和系统声音投到 Windows 电脑。有线模式走 USB 与 QuickTime 屏幕镜像协议，按设备原始分辨率和最高可用帧率采集。无线模式在局域网内提供 AirPlay 接收，发现服务使用 Windows 自带 DNS-SD，无需安装 Bonjour。

桌面窗口负责操作与布局。真正的设备会话、USB 采集、无线接收、音频输出和 GPU 呈现由独立的无头核心进程完成。视频帧不进入网页渲染管线。

## 核心能力

### 双模投屏与视频流

- **有线**：通过数据线连接 iPhone，使用 QuickTime USB 屏幕镜像协议，按原始分辨率和设备最高可用帧率投屏。
- **无线**：启动软件后自动开启 AirPlay 广播。iPhone 在控制中心选择本机名称并连接后，设备会出现在列表中；点击该设备后才开始展示画面与声音。多台设备可直接点击切换。
- **视频流与相册适配**：默认标准模式支持 AirPlay 视频流（`/play`）与 DLNA（`<名称> Video`），通过本机回环代理与内置硬件加速播放器（`hls.js` / `mpegts.js` / 原生 MP4）播放抖音直播、视频 App 及 iPhone 相册视频；相册静态图片在屏幕镜像下直接呈现。
- **兼容模式**：可在设置中开启「兼容模式（仅屏幕镜像）」，关闭视频流接收与 DLNA 广播，使禁止视频流投屏的应用保持在纯屏幕镜像模式。
- 无线画质可选最高可用、1080p 60 FPS、720p 30 FPS。修改接收名称、画质或兼容模式后，广播会自动重启。

### 双进程无头架构

- 轻量 **Tauri 2（WebView2）** 桌面前端 `iCast.exe`。
- 独立 **Rust 无头核心** `icast-core.exe`，通过 stdio 交换行分隔 JSON-RPC。
- 核心创建 D3D11 原生子窗口，嵌入桌面窗口做 GPU 呈现；画面按圆角裁剪，并支持无边框全屏。
- 核心可以脱离界面运行：`icast-core devices`、`diagnostics`、`serve`、`--self-test`。

### 共享低延迟音频

- 原生 Rust WASAPI **共享模式**输出，优先使用 `IAudioClient3` 的最小共享周期。
- 始终跟随 Windows 当前默认播放设备；系统切换默认设备后自动热切换。
- 不独占声卡，电脑上其他程序可以继续出声。
- 双模防抖动环形缓冲：有线启动预缓冲为 0 ms；无线模式吸收 Wi-Fi 突发抖动，并处理暂停与恢复。

### 快速停止与驱动引导

- 停止投屏或关闭软件后，界面与核心会尽快返回；USB 配置恢复交给独立后台进程 `icast-recovery.exe`。
- 首次有线使用时，仅为当前选中的 Apple USB 父设备引导采集驱动，并弹出 Windows UAC。
- 驱动助手与无线组件在加载前做 SHA-256 校验。
- 无线模式可独立使用，不需要 Bonjour，也不需要 Apple USB 驱动。

投屏过程中可以调节音量、静音，并保存原始尺寸 PNG 截图。程序默认连接 `Garmin-Lee/iCast` 的 GitHub Release 检查更新（可在设置中关闭或修改仓库），校验 SHA-256 后自动下载，用户可选择立即重启或在下次启动时完成替换。

## 有线与无线

| 项目 | 有线（QuickTime USB） | 无线（AirPlay） |
|---|---|---|
| 连接 | USB 数据线，需在 iPhone 上信任此电脑 | 同一局域网 |
| 画面 | 设备原始分辨率，最高可用帧率 | 最高可用 / 1080p 60 FPS / 720p 30 FPS |
| 音频缓冲 | 启动预缓冲 0 ms，面向低延迟 | 吸收 Wi-Fi 抖动，支持暂停与恢复 |
| 系统依赖 | Apple Mobile Device Support 或 Apple Devices | Windows DNS-SD，无需 Bonjour |
| 采集驱动 | 首次使用时为当前设备安装 libusb 过滤驱动 | 不需要 |
| 开始条件 | 点击已连接设备即开始投屏 | 启动后自动广播；设备出现在列表后，点击该设备即开始投屏 |
| 适用场景 | 延迟和画质优先 | 不便接线时使用 |

## 系统要求

- Windows 10 或 Windows 11 x64
- [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/)（Windows 11 通常已预装；Windows 10 若缺失需另行安装）
- 有线投屏还需要 Apple USB 支持，来源为以下任一官方组件：
  - Microsoft Store 中的 **Apple Devices**
  - 包含 **Apple Mobile Device Support** 的 iTunes 桌面版
- 无线投屏需要电脑与 iPhone 处于同一局域网，并允许专用网络上的本地接收

iCast 不重新分发 Apple 专有驱动包。缺少 Apple USB 支持时，有线模式会提示配置；无线模式不受影响。

## 架构

```
iCast.exe                         Tauri 2 桌面壳（WebView2）
  │  窗口、设置、窄权限命令白名单
  │  stdio · 行分隔 JSON-RPC
icast-core.exe                    Rust 无头核心
  ├─ iPhoneMirror.Core.dll        QuickTime USB / AirPlay 会话，C ABI 18
  ├─ D3D11 子窗口                 嵌入桌面窗口，视频不经过网页
  ├─ WASAPI 共享音频              跟随系统默认播放设备
  ├─ iPhoneMirror.Driver.exe      仅针对当前选中的 Apple USB 父设备
  ├─ Wireless\                    AirPlay 接收宿主与解码运行库
  └─ icast-recovery.exe           停止后恢复 USB；更新时替换程序文件
```

```mermaid
flowchart LR
  UI["iCast.exe<br/>Tauri 2 / WebView2"]
  Core["icast-core.exe<br/>JSON-RPC over stdio"]
  Native["iPhoneMirror.Core.dll<br/>C ABI 18"]
  Surface["D3D11 子窗口"]
  Audio["WASAPI 共享输出"]
  Host["WirelessHost<br/>命名管道"]
  Recovery["icast-recovery.exe"]

  UI --> Core
  Core --> Native
  Core --> Surface
  Core --> Audio
  Native --> Host
  Core --> Recovery
  Surface --> UI
```

发布包请保持完整目录，不要只复制 `iCast.exe`：

```
iCast.exe
LICENSE
NOTICE.md
THIRD_PARTY_NOTICES.md
README.md
resources/kernel/
  icast-core.exe
  icast-recovery.exe
  iPhoneMirror.Core.dll
  iPhoneMirror.Driver.exe
  Wireless/
  licenses/
```

## 快速开始

1. 完整解压发布包，运行 `iCast.exe`。启动后会自动开启 AirPlay 无线广播。
2. **有线**：用数据线连接 iPhone，解锁并点“信任此电脑”。若提示配置采集驱动，确认一次 Windows 管理员弹窗。在左侧设备列表中点击该设备即可开始投屏。
3. **无线**：在 iPhone 控制中心打开屏幕镜像，选择本机接收名称（默认 `iCast`）。设备出现在列表后，点击对应设备即可立即展示画面。多台设备可直接点击切换。
4. 声音走 Windows 默认播放设备。在系统中切换默认输出或拔插耳机后，投屏声音会跟随过去。

有线与无线设备显示在同一列表中。停止投屏后广播仍保持开启，便于再次连接。

## 快捷键

| 操作 | 方式 |
|---|---|
| 进入或退出全屏 | `F11`，或双击画面 |
| 退出全屏 | `Esc` |

全屏为无边框窗口模式，画面区域铺满当前显示器。

## 无头接口

在发布包中，核心位于 `resources\kernel\icast-core.exe`。请在该目录运行，或保证同目录下有完整运行库。

```powershell
cd resources\kernel

.\icast-core.exe --help
.\icast-core.exe --version
.\icast-core.exe devices
.\icast-core.exe diagnostics
.\icast-core.exe --self-test
.\icast-core.exe serve
```

| 命令 | 作用 |
|---|---|
| `serve`（或不带参数） | 启动行分隔 JSON-RPC 服务，供桌面壳或其他本地客户端使用 |
| `devices` | 列出当前 USB 连接的 iOS 设备（JSON） |
| `diagnostics` | 打印 Apple USB、驱动和协议环境诊断 |
| `--self-test` | 检查 C ABI 18、原生核心、AirPlay 运行库和 JSON 通道 |
| `update check --repo Garmin-Lee/iCast` | 查询指定仓库的最新正式 Release |
| `update status` | 查看已暂存的待更新状态 |

`serve` 模式下，客户端向标准输入写入一行 JSON 请求，并从标准输出读取一行 JSON 响应或事件。例如：

```json
{"id":1,"method":"hello","params":{}}
{"id":2,"method":"devices.refresh","params":{}}
{"id":3,"method":"diagnostics","params":{}}
```

桌面壳只转发白名单内的方法。直接与核心对话时，请自行约束调用来源，不要把 stdio 通道暴露到网络。

## 从源码构建

需要：

- Windows 10/11 x64
- Rust 1.82 或更高版本（含 `cargo`）
- MSVC 与 Windows SDK；也可设置便携工具链目录 `NM_TOOLCHAIN`
- 构建原生核心时需要能运行 `cl.exe` / `rc.exe`

在仓库根目录执行：

```powershell
# 可选：指向便携 MSVC / Windows SDK 根目录
$env:NM_TOOLCHAIN = 'C:\path\to\portable-msvc\msvc'

powershell -NoProfile -ExecutionPolicy Bypass -File scripts\PrepareRuntime.ps1
cargo build --workspace
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Package.ps1
```

`PrepareRuntime.ps1` 会按钉死的 SHA-256 获取 iPhoneMirror 1.8.3 运行库与源码归档，应用 `native/patches/` 中的补丁并重编 `iPhoneMirror.Core.dll`。`Package.ps1` 编译 Release 工作区，生成：

- 仓库上一级目录中的 `outputs\iCast\`
- `outputs\iCast-1.0.0-win-x64.zip` 以及对应的 `.sha256`

本地调试时，`Package.ps1` 也会把运行库同步到 `build\kernel-out`。然后可以：

```powershell
$env:ICAST_KERNEL_DIR = "$PWD\build\kernel-out"
.\target\debug\iCast.exe
```

PowerShell 5.1 读取含中文的脚本时，请保持脚本为 UTF-8（建议带 BOM），或显式使用 `-Encoding UTF8`。

## 测试

```powershell
cargo test --workspace
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Verify.ps1
```

`Verify.ps1` 会运行工作区单元测试；若已准备 `build\kernel-out`，还会执行 `icast-core --self-test` 和离线无线 IPC 夹具测试。真机投屏仍需在连接 iPhone 后人工确认。

## 许可与致谢

iCast 以 [GNU General Public License v3.0 only](LICENSE) 发布。完整的第三方组件、商标和无担保说明见 [NOTICE.md](NOTICE.md) 与 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。

本项目复用并改编了以下工作，详细许可见上述声明文件：

- [iPhoneMirror](https://github.com/RayrenSX/iPhoneMirror) 1.8.3 原生核心、驱动助手与无线宿主
- [AirPlayServer](https://github.com/xenos1337/AirPlayServer) 1.1.2 接收运行库
- [hls.js](https://github.com/video-dev/hls.js) 1.7.5 与 [mpegts.js](https://github.com/xqq/mpegts.js) 1.8.2（Apache-2.0，内置视频流播放）
- libusb 1.0.29 与 libusb-win32 1.2.6.0
- Tauri 2 与 Rust 生态依赖

感谢所有上游作者。对应源码获取方式见 `NOTICE.md`。

## 声明

iCast 按“原样”提供，不附带任何明示或默示担保。投屏内容只在本机或局域网内处理，项目本身不提供云端中转。请仅在你有权查看的设备上使用。
