# Boss Detector

[English](README.md) | **简体中文**

Boss Detector 是一款 Windows 桌面应用：从照片学习目标人物，在后台通过摄像头持续监测，目标出现时在屏幕右下角弹出提醒。检测过程不显示实时画面、不保留原始照片和视频、不联网。

## 主要功能

- **照片学习** — 导入 1–10 张清晰的单人照片（JPG/JPEG、PNG、BMP、WebP，每张 ≤20MB，自动纠正 EXIF 方向）。可以保存多个人物档案，但每次检测只监测一个目标。
- **后台监测** — 开始检测后主窗口关闭并驻留系统托盘；相机按运动门控分级值守（活跃采集、待机、深度休眠），在电脑闲置时也能持续检测。
- **右下角提醒** — 在主显示器右下角弹出置顶且不抢焦点的提醒窗口（“发现目标：<姓名>”与时间），可开启提示音；不进入任务栏。
- **智能重复提醒** — 目标一直停留在画面中不会反复提醒；离开达到设定的“离开后重新布防”时长后再次出现，才会重新提醒。
- **7 项时间设置** — 可在设置中调整离开后重新布防、确认窗口、启动扫描、活跃转待机、进入深度休眠、待机心跳与弹窗自动关闭时长；合法修改对运行中的引擎即时生效，不重启相机。
- **中英文切换** — 在“设置 → 语言 / Language”中选择“跟随系统 / 中文 / English”，默认跟随 Windows 显示语言。切换立即作用于主界面、托盘菜单、提醒弹窗、文件选择对话框与提示信息；已显示的弹窗在下次提醒时切换语言。
- **托盘控制** — 托盘菜单可打开主界面、暂停/恢复检测、停止检测或退出；暂停或停止时会关闭相机并熄灭指示灯。
- **本地化与隐私** — 档案使用 Windows DPAPI 按当前用户加密，原始学习照片不会复制到数据目录，检测画面不保存，应用不发起任何网络请求。

## 系统要求

- Windows 10 x64（22H2 及以上）或 Windows 11 x64
- Microsoft Edge WebView2 Runtime（通常随 Windows / Microsoft Edge 已安装；若缺失，安装程序会联网下载，安装阶段需要网络）
- 一个通过 DirectShow 访问的 USB 摄像头（当前版本主要使用 Logitech BRIO 验证；Logitech C920 预期可用但尚未完整验证）
- x64 CPU，无需 GPU
- 按当前用户安装，无需管理员权限

## 下载与安装

从 [v0.2.0 发布页面](https://github.com/yaleyin/boss-detector/releases/tag/v0.2.0) 下载：

- Windows 安装包：`Boss.Detector_0.2.0_x64-setup.exe`
- 校验文件：`SHA256SUMS.txt`（随 Release 附带）

**SHA-256**

- `Boss.Detector_0.2.0_x64-setup.exe` — `8904222c87cbdb395b4394ccab12ff5160f8f531bad2428bbc0b7d321af9cc83` (22,037,586 bytes / 21.02 MiB)
- `boss-detector.exe` — `651af6e1b69f5ad472ea0c97b47056cd9eb8d8ba1c882076be2622a1b8520f33` (7,558,144 bytes / 7.21 MiB)

运行前可在 PowerShell 中校验安装包：

```powershell
Get-FileHash -Algorithm SHA256 "Boss.Detector_0.2.0_x64-setup.exe"
```

安装包**未做代码签名**，Windows SmartScreen 可能显示“已保护你的电脑”。核对 SHA-256 与发布页面一致后，选择“更多信息 → 仍要运行”。

安装程序会：

- 按当前用户安装（无需管理员权限）；
- 在安装或卸载前自动结束正在运行的 Boss Detector 实例，托盘驻留的实例不会阻塞覆盖安装；
- 根据 Windows 显示语言自动使用简体中文或 English 界面；
- 从 0.1.x 升级时保留已有的档案与设置。

## 快速上手

1. 从开始菜单启动 **Boss Detector**，确认已检测到相机。这一步只枚举设备，不会打开相机或点亮指示灯。
2. 在学习向导中选择目标人物的 3–5 张清晰照片（正面、不同角度与光线；日常戴眼镜请包含戴眼镜的照片）。应用会逐张检查是否仅有一张人脸并显示裁剪预览。
3. 命名并保存档案，在主页选中该档案，点击“开始检测”。
4. 主窗口会转移到托盘；目标被确认出现时，右下角弹出提醒。单击托盘图标或使用托盘菜单可打开状态面板、暂停/恢复、停止或修改设置。
5. 关闭主窗口不会退出程序；真正退出请使用托盘菜单中的“退出”。

完整图文说明、时间设置参考、数据位置、卸载步骤与常见问题：

- [用户指南（简体中文）](docs/user-guide.md)
- [User guide (English)](docs/user-guide.en.md)

## 隐私与安全

- **数据只留在本机。** 应用不上传照片、特征或检测画面，没有遥测、账号系统、云同步或自动更新。
- **档案使用 Windows DPAPI 按当前用户加密。** 存放在 `%LOCALAPPDATA%\BossDetector\profiles\<id>.bin`，同一台电脑上的其他 Windows 用户无法直接解密。
- **不保留原始照片。** 仅保存姓名、加密的人脸特征与一张 112×112 的裁剪缩略图；学习照片不会复制到数据目录，检测过程不会写入截图或视频。
- **日志不含敏感内容。** `app.log` 只记录状态与错误类别，不记录档案姓名、相似度或图像。
- **卸载不会删除数据。** 如需彻底清除档案、设置与日志，请在卸载后手动删除 `%LOCALAPPDATA%\BossDetector`。
- 人脸特征与人脸图像属于敏感个人信息，请仅在已获授权的场景使用本软件。

## 已知限制

- **后台 CPU 占用偏高。** 在参考测试机（2 核 4 线程 Intel Core i7-7600U 笔记本、16GB 内存、Windows 10 22H2、Logitech BRIO）上，单核 CPU 占用约为：空闲 19.55%、深度休眠 17.82%、活跃 34.24%；冷启动约 2.5 秒。空闲时的开销主要来自相机采集与 720p@30 解码，这是当前版本已知的取舍。
- **每次只监测一个目标。** 可保存多个档案，但同时只监测一个人。
- **不做活体检测。** 打印照片、手机屏幕中的人脸照片等也可能触发提醒。
- **尚未完整验证：** Windows 11、Logitech C920、真实场景识别精度与真实开机自启。主要测试在 Windows 10 22H2 x64 + Logitech BRIO 上完成。
- **精度取决于你的照片。** 默认阈值基于少量公开样本人像校准；口罩、帽子、墨镜、逆光、远距离与极短瞬间出现等情况不保证识别。请用自己的照片验证，并按需调整灵敏度。
- **安装包未签名**，SmartScreen 会给出提示。
- **监测期间相机指示灯常亮。** 检测不会在帧间关闭相机；只有暂停、停止或退出才会释放相机。
- **其他边界：** 不支持 HEIC，不内置离线 WebView2 运行时，无自动更新，不支持同时多相机或多实例。

## 从源码构建

环境要求：

- Windows 10/11 x64
- 安装 C++ 桌面工作负载的 Visual Studio Build Tools
- Rust stable（MSVC 工具链）
- Node.js 24 LTS 与 pnpm；Tauri CLI 为项目开发依赖（`pnpm tauri ...`）
- WebView2 Runtime
- 首次构建需要网络（npm registry、crates.io，以及打包阶段由 Tauri 下载的 NSIS / WebView2 工具）

人脸模型与 ONNX Runtime DLL 已随仓库放在 `src-tauri/resources/` 下，构建前请确认文件齐全。

```powershell
pnpm install
pnpm test
pnpm build
cargo test --manifest-path crates/boss-core/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
pnpm tauri build
```

构建产物：

- `src-tauri/target/release/boss-detector.exe`
- `src-tauri/target/release/bundle/nsis/Boss Detector_0.2.0_x64-setup.exe`

开发时可用 `pnpm tauri dev` 启动 Vite 开发服务器与应用。运行测试或开发构建时，可将 `BOSS_DETECTOR_DATA_DIR` 指向临时目录并设置 `BOSS_DETECTOR_NO_AUTOSTART=1`，避免写入真实用户数据或 Windows 启动项。

## 仓库结构

| 路径 | 内容 |
|---|---|
| `src/` | React + TypeScript 前端：相机向导、主页、学习向导、检测面板、设置与中英文字典 |
| `src-tauri/` | Tauri 2 壳：命令与事件、托盘、原生提醒弹窗、单实例、开机自启、资源加载与打包配置 |
| `src-tauri/resources/` | 随包人脸模型（SCRFD-500M、ArcFace w600k_mbf）、ONNX Runtime DLL、原创提示音与许可文本 |
| `crates/boss-core/` | 纯 Rust 核心库：DirectShow 相机采集、运动门控、人脸检测与识别、匹配、DPAPI 档案存储与引擎状态机 |
| `docs/` | 中文与英文用户指南 |
| `licenses/` | 第三方许可原文与自动生成的 Rust/npm 依赖清单 |
| `README.md`、`README.zh-CN.md` | 英文与中文说明 |
| `CHANGELOG.md` | 版本更新记录 |
| `LICENSE`、`THIRD_PARTY_NOTICES.md` | 项目许可与第三方声明 |

## 许可与模型声明

- Boss Detector 的源代码、界面、图标与提示音以 **MIT License** 发布，见 [LICENSE](LICENSE)。
- **预训练人脸模型不在 MIT 许可范围内。** 人脸检测模型 SCRFD-500M 与人脸识别模型 ArcFace w600k_mbf 来自 InsightFace `buffalo_s` 模型包，其预训练权重通常仅限非商业研究用途。个人本机使用无碍；**商业分发前请更换许可兼容的模型，或取得权利方授权。** 详见 [src-tauri/resources/THIRD_PARTY_NOTICES.md](src-tauri/resources/THIRD_PARTY_NOTICES.md)。
- **ONNX Runtime 1.20.1** 以 MIT License 分发，并附有上游第三方声明，见 `src-tauri/resources/licenses/onnxruntime-LICENSE.txt` 与 `src-tauri/resources/licenses/onnxruntime-ThirdPartyNotices.txt`。
- 其他组件：Tauri 2 与 `tauri-plugin-single-instance`（MIT OR Apache-2.0）、`windows` crate（MIT OR Apache-2.0）、React / React DOM（MIT）、Vite（MIT）。完整的 Rust 与 npm 依赖清单见 [`licenses/cargo-dependencies.md`](licenses/cargo-dependencies.md) 与 [`licenses/npm-dependencies.md`](licenses/npm-dependencies.md)，许可原文与补充说明见 [`licenses/`](licenses/)。
- 汇总说明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。本仓库内容不构成法律意见；条款表述不明确时，以 `licenses/` 中的原文或上游包为准。

## 问题反馈

- 问题与功能建议：[GitHub Issues](https://github.com/yaleyin/boss-detector/issues)
- 源代码：[github.com/yaleyin/boss-detector](https://github.com/yaleyin/boss-detector)
- 发布版本：[github.com/yaleyin/boss-detector/releases](https://github.com/yaleyin/boss-detector/releases)
