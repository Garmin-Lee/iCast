# iCast 离线无线媒体集成测试

本目录提供可重复、完全离线的 Windows 无线媒体集成测试，使用轻量级模拟宿主对接真实 `iPhoneMirror.Core.dll` 的无线接收与会话 API，不打开任何网络端口、不接触 USB、不启动主程序或桌面窗口，也不修改开发或输出目录中的组件。

## 运行命令

在仓库根目录执行（默认使用 `build/kernel-out`）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tests/wireless-fixture/Run-WirelessFixtureTest.ps1
```

指定内核目录（支持相对路径）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tests/wireless-fixture/Run-WirelessFixtureTest.ps1 -KernelDir ..\outputs\iCast\resources\kernel
```

保留临时诊断日志（`core-protocol.log` 与 `host-report.txt`）：

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File tests/wireless-fixture/Run-WirelessFixtureTest.ps1 -KeepTemp
```

## 文件说明

- `IpcProtocol.cs`：与上游 `IpcProtocol.h`（v7，392 字节打包头）对齐的二进制序列化器及合成 I420/PCM16 信号定义。
- `MockWirelessHost.cs`：由 `WirelessReceiverHub` 启动的离线本机模拟宿主，仅通过 `--pipe` 与 `--stop-event` 通信，按本地事件分阶段发送合成发现、视频、音频和断开消息。
- `WirelessIntegrationTest.cs`：加载目标目录的真实 `iPhoneMirror.Core.dll`，覆盖 `im_wireless_receiver_start_ex`、`im_refresh_wireless_devices`、`im_wireless_session_create`、BGRA8/NV12 视频帧读取、PCM16 队列读取与格式过滤、分辨率切换、断开清理及停机回收。
- `Run-WirelessFixtureTest.ps1`：编译测试产物到 `build/fixture/bin` 并在隔离临时目录中执行测试。
