# 参与贡献

感谢你改进 iCast。提交代码、文档或问题报告前，请先阅读本文和 [SECURITY.md](SECURITY.md)。

## 报告问题之前

- 使用最新发布版或当前主分支构建。
- 先搜索已有 Issue。
- 从日志、截图和诊断输出中去掉 UDID、设备名称、配对记录和手机上的私人画面。
- 不要上传未脱敏的 USB 抓包。协议数据可能包含稳定设备标识。
- 驱动提权、完整性校验、内存安全或未授权投屏相关问题，按 [SECURITY.md](SECURITY.md) 私下报告，不要先开公开 Issue。

## 仓库结构

```
apps/desktop/          Tauri 2 桌面壳与 WebView2 前端
  src-tauri/           窗口、窄权限命令、拉起 icast-core
  ui/                  HTML / CSS / JS 界面
crates/
  icast-protocol/      行分隔 JSON-RPC 类型
  icast-audio/         WASAPI 共享输出与双模抖动缓冲
  icast-core/          无头会话服务
  icast-cli/           生成 icast-core.exe
  icast-recovery/      USB 恢复与更新文件替换
  icast-updater/       GitHub Release 检查、校验与暂存
native/
  BuildNative.ps1      重编 iPhoneMirror.Core.dll
  patches/             C++20 补丁
scripts/
  PrepareRuntime.ps1   钉死哈希的运行库与源码准备
  Package.ps1          Release 打包
  Verify.ps1           测试入口
tests/wireless-fixture 离线无线 IPC 夹具
```

桌面壳不直接加载协议 DLL。界面通过白名单命令与核心通信；视频由核心的 D3D11 子窗口呈现。

## 开发环境

- Windows 10/11 x64
- Rust 1.82 或更高版本
- MSVC 与 Windows SDK；可选便携工具链 `NM_TOOLCHAIN`
- WebView2 Runtime

准备运行库并编译：

```powershell
$env:NM_TOOLCHAIN = 'C:\path\to\portable-msvc\msvc'   # 可选
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\PrepareRuntime.ps1
cargo build --workspace
```

本地运行桌面壳前，需要完整的核心目录。`scripts\Package.ps1` 会把运行库同步到 `build\kernel-out`。然后：

```powershell
$env:ICAST_KERNEL_DIR = "$PWD\build\kernel-out"
.\target\debug\iCast.exe
```

无头核心可单独调试：

```powershell
.\build\kernel-out\icast-core.exe --self-test
.\build\kernel-out\icast-core.exe diagnostics
.\build\kernel-out\icast-core.exe serve
```

## 测试规范

提交前至少运行：

```powershell
cargo test --workspace
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\Verify.ps1
```

约定：

- 协议解析、状态机、音频缓冲、哈希校验或更新流程有变化时，补充或更新对应单元测试。
- 修改 `native/patches/` 后，重新运行 `PrepareRuntime.ps1 -Rebuild`，确认 C ABI 仍为 18。
- 修改无线宿主交互后，运行 `tests/wireless-fixture`。
- 真机问题请注明 iPhone 型号（ProductType）和 iOS 版本，不要公开 UDID。
- 不要为了“更稳”而加入无界音视频队列。有线路径保持低延迟；无线路径只保留吸收抖动所需的有界缓冲。

## 代码约定

- Rust：edition 2021，`GPL-3.0-only`，公开接口保持现有 JSON-RPC 字段风格（camelCase）。
- 前端：保持现有窗口结构与控件，不加入操作说明小字或来源免责口号。
- C++ 补丁：C++20，UTF-8，改动集中在 `native/patches/`，并保证 `UsbRecoveryHandoff.h` 与 `icast-recovery.exe` 使用同一套命名对象。
- 上游文件名保持不变：`iPhoneMirror.Core.dll`、`iPhoneMirror.Driver.exe`、`iPhoneMirror.WirelessHost.exe`。这些名字属于上游 ABI 或哈希钉死对象。
- 新增第三方依赖时，同步更新 `NOTICE.md` 与 `THIRD_PARTY_NOTICES.md`。
- 用户可见流程、快捷键、系统要求或打包布局变化时，同步更新 `README.md` 与 `README.en.md`。

## 提交与 Pull Request

1. 一个 Pull Request 只处理一类问题。
2. 提交说明用完整句子写清动机和结果，例如：`缩短停止投屏后核心退出等待`。
3. 说明协议、驱动、渲染、音频或界面行为上的变化。
4. 界面改动请附不含私人手机内容的截图。
5. 驱动安装范围、提权、运行库哈希、无线接收确认或第三方许可的改动需要额外说明。
6. 不要提交 `target/`、`build/`、`settings.json`、日志、本机工具链或 Apple 安装包。

提交说明、分支名和注释中不要加入生成工具署名。

## 许可

提交贡献即表示你有权提供这些内容，并同意按本项目的 GNU General Public License v3.0 only 许可它们。第三方代码必须保留其原许可证，并在声明文件中列出。
