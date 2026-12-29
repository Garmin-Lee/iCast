# 发布检查清单

发布 iCast 新版本前逐项确认。版本号与根目录 `Cargo.toml` 中的 workspace version 保持一致。

## 源码与版本

- [ ] `Cargo.toml`、桌面 `tauri.conf.json` 与关于页显示的版本一致
- [ ] `CHANGELOG.md` 已把本版本从 Unreleased 移到带日期的条目
- [ ] `README.md` / `README.en.md` 中的版本号、系统要求和命令与当前实现相符
- [ ] 工作区可在干净目录完成 `cargo test --workspace`

## 运行库与哈希

- [ ] `scripts/PrepareRuntime.ps1` 成功，上游运行库与源码归档 SHA-256 匹配
- [ ] `iPhoneMirror.Driver.exe` SHA-256 为 `87C44380C84268309924C5777E87232B27D249B2F78F351259EF516DE8B8EE65`
- [ ] `iPhoneMirror.WirelessHost.exe` 由 `native/BuildNative.ps1` 重编并经编译期 SHA-256 绑定与 `--check-runtime` 通过
- [ ] `Wireless/licenses/SHA256SUMS.txt` 与实际 DLL 一致
- [ ] 重编后的 `iPhoneMirror.Core.dll` 报告 C ABI 18
- [ ] `icast-core.exe --self-test` 通过

## 许可与声明

- [ ] 包根目录包含 `LICENSE`、`NOTICE.md`、`THIRD_PARTY_NOTICES.md`、`README.md`
- [ ] `resources/kernel/licenses/` 含 libusb、libusb-win32、WPF-UI 文本
- [ ] `resources/kernel/Wireless/licenses/` 含 MIT、PlayFair GPL、FFmpeg LGPL、`NOTICE-FDK-AAC.txt`、`SOURCE.md`、`SHA256SUMS.txt`
- [ ] 声明文件只描述本版本实际分发的组件
- [ ] 未把 Apple 专有驱动包、iTunes 或 Apple Devices 安装程序打进 Release

## 打包内容

- [ ] `scripts/Package.ps1` 成功
- [ ] 压缩包包含 `iCast.exe`、`resources/kernel/icast-core.exe`、`resources/kernel/icast-recovery.exe`
- [ ] 压缩包包含有线运行库、`Wireless/` 目录和许可证目录
- [ ] 压缩包不含 `settings.json`、`logs/`、本机路径或调试符号目录
- [ ] 已生成 `iCast-<version>-win-x64.zip` 与对应 `.sha256`

## 功能核对

- [ ] 有线：信任电脑后自动出现在设备列表，必要时仅为当前设备安装采集驱动，点击设备开始/切换投屏、停止投屏正常
- [ ] 停止或关闭后界面迅速返回，USB 设备随后恢复可再次连接
- [ ] 无线：启动软件后自动开启广播，iPhone 连接后出现在设备列表，点击对应设备才展示音视频，退出软件后停止广播与释放端口
- [ ] 音频走系统默认播放设备，切换默认输出后投屏声音跟随，其他应用仍可出声
- [ ] `F11`、双击画面、`Esc` 全屏行为正常
- [ ] 若本版本启用更新：未配置仓库时不访问网络；配置后能检查、校验并暂存更新

## 发布

- [ ] 使用 annotated tag，例如 `v1.0.0`
- [ ] Release 说明摘自 `CHANGELOG.md`，并附上 zip 与 sha256
- [ ] 对应源码可通过该 tag 获取，`NOTICE.md` 中的源码说明仍然有效
- [ ] 文档与默认更新配置指向实际仓库 `Garmin-Lee/iCast`
