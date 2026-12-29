<p align="center">
  <img src="apps/desktop/ui/assets/icon.png" width="96" alt="iCast">
</p>

<h1 align="center">iCast</h1>

<p align="center">
  High-frame-rate wired and wireless iPhone mirroring for Windows x64.<br>
  QuickTime USB capture at native resolution, plus Bonjour-free AirPlay reception.
</p>

<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong></p>

<p align="center">
  <a href="LICENSE"><img alt="GPL-3.0-only" src="https://img.shields.io/badge/license-GPL--3.0--only-3DA639.svg"></a>
  <img alt="Windows 10 and 11 x64" src="https://img.shields.io/badge/Windows-10%20%7C%2011%20x64-0078D4">
  <img alt="Version 1.0.0" src="https://img.shields.io/badge/version-1.0.0-informational">
</p>

> [!IMPORTANT]
> iCast is not an Apple product and is not endorsed or supported by Apple. QuickTime, AirPlay, and iPhone are trademarks of Apple Inc., used here only to describe compatibility.
> Wired capture uses Apple’s private screen-mirroring protocol and may need updates for future iOS releases.
> Current packages target Windows 10/11 x64. Until a build is commercially Authenticode-signed, Windows may show SmartScreen or unknown-publisher warnings.

## What iCast is

iCast 1.0.0 mirrors an iPhone display and system audio to a Windows PC. Wired mode uses USB and the QuickTime screen-mirroring protocol at the device’s native resolution and highest available frame rate. Wireless mode receives AirPlay on the local network and advertises through the Windows DNS-SD APIs, so Bonjour is not required.

The desktop window handles controls and layout. Device sessions, USB capture, wireless reception, audio output, and GPU presentation run in a separate headless core process. Video frames never enter the web rendering pipeline.

## Highlights

### Dual-mode mirroring & video casting

- **Wired:** connect the iPhone with a cable and capture through QuickTime USB at native resolution and the highest available frame rate.
- **Wireless:** AirPlay advertising starts automatically when the app launches. After an iPhone connects from Control Center, the device appears in the list; picture and audio are shown only after you click that device. Additional devices can be selected directly to switch.
- **Video streams & Photos videos:** Standard mode supports AirPlay URL video casting (`/play`) and DLNA (`<name> Video`), playing HLS live streams, FLV/TS streams, and iPhone Photos videos through a signed loopback proxy and bundled hardware-accelerated playback (`hls.js`, `mpegts.js`, and native MP4/MOV). Still photos in Photos display directly while screen mirroring.
- **Compatibility mode:** Toggle **Compatibility Mode** in Settings to stay in pure screen-mirroring mode (blocks video-stream casting and disables DLNA) for apps that disallow external video casting.
- Wireless quality can be set to maximum available, 1080p 60 FPS, or 720p 30 FPS. Changing the receiver name, quality, or compatibility mode restarts advertising automatically.

### Headless two-process design

- A lightweight **Tauri 2 (WebView2)** desktop shell, `iCast.exe`.
- A separate **Rust headless core**, `icast-core.exe`, speaking line-delimited JSON-RPC over stdio.
- The core creates a native D3D11 child window, embeds it in the desktop window, and presents frames on the GPU, including rounded corners and borderless fullscreen.
- The core can run without the UI: `icast-core devices`, `diagnostics`, `serve`, and `--self-test`.

### Shared low-latency audio

- Native Rust WASAPI **shared-mode** output, preferring the minimum shared period from `IAudioClient3`.
- Playback always follows the current Windows default output device and switches when the system default changes.
- The audio device is not taken exclusively, so other applications keep playing sound.
- Dual-mode jitter buffering: wired startup prebuffer is 0 ms; wireless mode absorbs Wi-Fi bursts and handles pause and resume.

### Fast stop and driver bootstrap

- Stopping a session or closing the app returns quickly. USB configuration restore is handed to the detached worker `icast-recovery.exe`.
- On first wired use, iCast installs the capture filter only for the currently selected Apple USB parent device, after a Windows UAC prompt.
- The driver helper and wireless components are SHA-256 checked before use.
- Wireless mode works on its own and does not require Bonjour or Apple USB drivers.

During a session you can change volume, mute, and save a native-resolution PNG screenshot. By default iCast checks `Garmin-Lee/iCast` GitHub Releases (configurable or toggleable in Settings), verifies SHA-256 checksums before staging updates, and lets you restart now or apply them automatically on the next launch.

## Wired vs wireless

| | Wired (QuickTime USB) | Wireless (AirPlay) |
|---|---|---|
| Link | USB cable; trust this computer on the iPhone | Same local network |
| Picture | Native device resolution, highest available frame rate | Maximum / 1080p 60 FPS / 720p 30 FPS |
| Audio buffer | 0 ms startup prebuffer, tuned for latency | Absorbs Wi-Fi jitter; pause and resume |
| System dependency | Apple Mobile Device Support or Apple Devices | Windows DNS-SD; Bonjour is not required |
| Capture driver | libusb filter installed for the current device on first use | Not required |
| Start condition | Click a connected device to start | Advertising starts with the app; click the listed device to start |
| Best for | Latency and image quality | When a cable is inconvenient |

## Requirements

- Windows 10 or Windows 11 x64
- [WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) (usually present on Windows 11; install it on Windows 10 if missing)
- Wired mirroring also needs Apple USB support from one of:
  - **Apple Devices** from the Microsoft Store
  - Desktop iTunes that includes **Apple Mobile Device Support**
- Wireless mirroring needs the PC and iPhone on the same LAN, with local reception allowed on private networks

iCast does not redistribute Apple’s proprietary driver packages. If Apple USB support is missing, wired mode asks you to configure it; wireless mode is unaffected.

## Architecture

```
iCast.exe                         Tauri 2 desktop shell (WebView2)
  │  window, settings, narrow command allow-list
  │  stdio · line-delimited JSON-RPC
icast-core.exe                    Rust headless core
  ├─ iPhoneMirror.Core.dll        QuickTime USB / AirPlay sessions, C ABI 18
  ├─ D3D11 child window           embedded in the desktop window; video bypasses the web view
  ├─ WASAPI shared audio          follows the system default output device
  ├─ iPhoneMirror.Driver.exe      only for the currently selected Apple USB parent
  ├─ Wireless\                    AirPlay host and decoder runtime
  └─ icast-recovery.exe           USB restore after stop; file replacement for updates
```

```mermaid
flowchart LR
  UI["iCast.exe<br/>Tauri 2 / WebView2"]
  Core["icast-core.exe<br/>JSON-RPC over stdio"]
  Native["iPhoneMirror.Core.dll<br/>C ABI 18"]
  Surface["D3D11 child window"]
  Audio["WASAPI shared output"]
  Host["WirelessHost<br/>named pipe"]
  Recovery["icast-recovery.exe"]

  UI --> Core
  Core --> Native
  Core --> Surface
  Core --> Audio
  Native --> Host
  Core --> Recovery
  Surface --> UI
```

Keep the release folder intact. Copying `iCast.exe` alone is not enough:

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

## Quick start

1. Extract the full release package and run `iCast.exe`. AirPlay advertising starts automatically.
2. **Wired:** connect the iPhone, unlock it, and tap Trust This Computer. If iCast asks to configure the capture driver, approve the Windows administrator prompt once. Click the device in the sidebar to start mirroring.
3. **Wireless:** on the iPhone, open Screen Mirroring in Control Center and pick this PC’s receiver name (`iCast` by default). After the device appears in the list, click it to show the picture immediately. Click another listed device to switch.
4. Audio uses the Windows default playback device. If you change the default output or unplug headphones, mirroring audio follows.

Wired and wireless devices share one list. Stopping a session leaves advertising on so the iPhone can connect again.

## Shortcuts

| Action | Input |
|---|---|
| Enter or leave fullscreen | `F11`, or double-click the picture |
| Leave fullscreen | `Esc` |

Fullscreen is a borderless window that covers the current display.

## Headless interface

In a release package the core is `resources\kernel\icast-core.exe`. Run it from that directory so the matching runtime libraries are found.

```powershell
cd resources\kernel

.\icast-core.exe --help
.\icast-core.exe --version
.\icast-core.exe devices
.\icast-core.exe diagnostics
.\icast-core.exe --self-test
.\icast-core.exe serve
```

| Command | Purpose |
|---|---|
| `serve` (or no arguments) | Start the line-delimited JSON-RPC server for the desktop shell or another local client |
| `devices` | List USB-connected iOS devices as JSON |
| `diagnostics` | Print Apple USB, driver, and protocol environment diagnostics |
| `--self-test` | Check C ABI 18, the native core, the AirPlay runtime, and the JSON channel |
| `update check --repo Garmin-Lee/iCast` | Query the latest stable Release of the given repository |
| `update status` | Show staged pending-update state |

In `serve` mode, a client writes one JSON request per line to standard input and reads one JSON response or event per line from standard output. Example:

```json
{"id":1,"method":"hello","params":{}}
{"id":2,"method":"devices.refresh","params":{}}
{"id":3,"method":"diagnostics","params":{}}
```

The desktop shell forwards only allow-listed methods. If you talk to the core directly, constrain who can reach the stdio channel and do not expose it on the network.

## Build from source

You need:

- Windows 10/11 x64
- Rust 1.82 or later, including `cargo`
- MSVC and the Windows SDK; a portable toolchain directory may be supplied as `NM_TOOLCHAIN`
- `cl.exe` and `rc.exe` available when rebuilding the native core

From the repository root:

```powershell
# Optional: portable MSVC / Windows SDK root
$env:NM_TOOLCHAIN = 'C:\path\to\portable-msvc\msvc'

powershell -NoProfile -ExecutionPolicy Bypass -File scripts\PrepareRuntime.ps1
cargo build --workspace
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Package.ps1
```

`PrepareRuntime.ps1` downloads the iPhoneMirror 1.8.3 runtime and source archives, checks pinned SHA-256 values, applies the patches in `native/patches/`, and rebuilds `iPhoneMirror.Core.dll`. `Package.ps1` builds the Release workspace and writes:

- `outputs\iCast\` in the parent directory of this repository
- `outputs\iCast-1.0.0-win-x64.zip` and a matching `.sha256` file

For local debugging, `Package.ps1` also stages the runtime into `build\kernel-out`. Then:

```powershell
$env:ICAST_KERNEL_DIR = "$PWD\build\kernel-out"
.\target\debug\iCast.exe
```

Windows PowerShell 5.1 needs UTF-8 (preferably with BOM) when reading scripts that contain non-ASCII text, or an explicit `-Encoding UTF8`.

## Tests

```powershell
cargo test --workspace
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Verify.ps1
```

`Verify.ps1` runs workspace unit tests. If `build\kernel-out` is already prepared, it also runs `icast-core --self-test` and the offline wireless IPC fixture. Real-device mirroring still needs a connected iPhone and a manual check.

## License and acknowledgements

iCast is released under the [GNU General Public License v3.0 only](LICENSE). Third-party components, trademarks, and the warranty disclaimer are documented in [NOTICE.md](NOTICE.md) and [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

This project reuses and adapts:

- [iPhoneMirror](https://github.com/RayrenSX/iPhoneMirror) 1.8.3 native core, driver helper, and wireless host
- [AirPlayServer](https://github.com/xenos1337/AirPlayServer) 1.1.2 receiver runtime
- [hls.js](https://github.com/video-dev/hls.js) 1.7.5 and [mpegts.js](https://github.com/xqq/mpegts.js) 1.8.2 (Apache-2.0, bundled video-stream playback)
- libusb 1.0.29 and libusb-win32 1.2.6.0
- Tauri 2 and the Rust crate ecosystem

Thanks to the upstream authors. Corresponding-source details are in `NOTICE.md`.

## Disclaimer

iCast is provided “as is”, without warranty of any kind. Mirroring stays on the local machine or LAN; the project does not operate a cloud relay. Use it only with devices you are allowed to view.
