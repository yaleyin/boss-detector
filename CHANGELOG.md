# Changelog / 更新日志

All notable changes to Boss Detector are documented here. / Boss Detector 的主要变更记录于此。

## v0.2.0

### 简体中文

- **新增界面语言切换**：设置页新增“语言 / Language”，可选“跟随系统 / 中文 / English”，默认跟随 Windows 显示语言。切换立即生效，无需重启或重开相机；主界面、托盘菜单、提醒弹窗、文件选择对话框、状态与错误提示同步切换。
- **新增双语文档**：英文 `README.md` 与中文 `README.zh-CN.md`，英文 `docs/user-guide.en.md` 与中文 `docs/user-guide.md`，并补充 `LICENSE`、`THIRD_PARTY_NOTICES.md` 与本更新日志。
- **版本与安装包**：版本号更新为 0.2.0，安装包为 `Boss.Detector_0.2.0_x64-setup.exe`；安装器界面提供简体中文与 English，根据 Windows 显示语言自动选择。
- 语言偏好保存在本地设置中（`settings.json`），支持“跟随系统”解析；旧版设置文件缺少该字段时按“跟随系统”处理。

### English

- **Interface language switching:** a new "Language / 语言" option in Settings with "Follow system / 中文 / English"; the default follows the Windows display language. The change takes effect immediately, without restarting the app or reopening the camera, and applies to the main window, tray menu, alert popup, file dialogs, and status/error messages.
- **Bilingual documentation:** English `README.md` and Chinese `README.zh-CN.md`, English `docs/user-guide.en.md` and Chinese `docs/user-guide.md`, plus `LICENSE`, `THIRD_PARTY_NOTICES.md`, and this changelog.
- **Version and installer:** version bumped to 0.2.0; the installer is `Boss.Detector_0.2.0_x64-setup.exe`. The installer UI is available in Simplified Chinese and English and is chosen automatically from the Windows display language.
- The language preference is stored in the local settings file (`settings.json`) and supports "Follow system"; older settings files without the field are treated as "Follow system".

## v0.1.1

### 简体中文

- **7 项时间设置**：设置页新增“时间设置”，可调整离开后重新布防、确认窗口、启动扫描、活跃转待机、进入深度休眠、待机心跳检测间隔与提醒弹窗自动关闭时长；带范围与跨字段校验，保存后对运行中的引擎即时生效（弹窗时长从下一次弹窗起生效）。
- **安装器改进**：安装或卸载前自动结束正在运行的 Boss Detector 实例，托盘驻留时可直接覆盖安装。
- 修复与打磨：相机错误提示、启动预检、损坏档案重置等。

### English

- **Seven timing settings:** the Settings page gains a "Time settings" section for re-arm after leaving, confirmation window, start-up scan, active-to-idle, deep idle, idle heartbeat interval, and popup auto-close; values are range- and cross-checked, applied immediately to a running engine on save (the popup duration applies from the next popup).
- **Installer improvements:** any running Boss Detector instance is closed automatically before installing or uninstalling, so a tray-resident instance no longer blocks an in-place upgrade.
- Fixes and polish: camera error messages, start-up pre-checks, and resetting corrupt profiles.

## v0.1.0

### 简体中文

- **首次发布**：从照片学习目标人物（1–10 张单人照）、多档案 / 单目标、托盘后台监测、屏幕右下角提醒弹窗、暂停 / 恢复 / 停止、开机自启（默认关闭）、DPAPI 加密的本地档案、无网络请求；NSIS 安装包按当前用户安装，体积不超过 40 MB。

### English

- **First release:** learn a target person from photos (1–10 single-person photos), multiple profiles with a single target per detection, background monitoring from the tray, a bottom-right alert popup, pause/resume/stop, launch at startup (off by default), DPAPI-encrypted local profiles, and no network requests; a per-user NSIS installer under 40 MB.
