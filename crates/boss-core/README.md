# boss-core（Boss Detector 核心库）

纯 Rust 生产核心库，不依赖 Tauri，可无界面测试。负责：DirectShow 相机取流与错误分类、SCRFD-500M + ArcFace `w600k_mbf` 人脸管线（`ort` + ONNX Runtime CPU）、320×180 灰度运动门控、匹配确认/冷却状态机、单张照片学习与 DPAPI 加密档案、设置、以及托盘后台检测引擎状态机。运行时零网络请求、无遥测；日志/错误信息不包含图像或特征数据。

> **相机层使用 DirectShow COM**（不使用 Media Foundation，也不用 nokhwa）：在测试机上 Media Foundation 桌面通道对普通进程返回 `ActivateObject: E_ACCESSDENIED`，而 DirectShow 可正常取流（见下文「DirectShow 验证」）。

## 目录结构

| 文件 | 内容 |
|---|---|
| `src/lib.rs` | 文档与 re-export |
| `src/error.rs` | `CoreError`、`Result<T>` |
| `src/config.rs` | `Sensitivity`、`MatchConfig`（临时校准阈值）、`EngineTuning` |
| `src/camera.rs` | `CameraError`、`CameraStatus`、`CameraInfo`、`Frame`、`FrameSource`、枚举/打开、测试用 Mock 帧源 |
| `src/dshow.rs` | DirectShow 枚举/建图/SampleGrabber 取流（RGB24、最新帧） |
| `src/face.rs` | `init_ort`、`FaceEngine`（检测/对齐/特征/余弦）、`FaceAnalyzer`、`ModelAnalyzer` |
| `src/imgutil.rs` | 解码（EXIF 方向）、缩放、320×180 灰度、模糊度、JPEG 编解码 |
| `src/motion.rs` | 帧差门控与噪声底自适应阈值 |
| `src/matcher.rs` | 匹配确认/单帧高置信/冷却/重新布防状态机 |
| `src/profile.rs` | `Profile`、`learn_photo`、姓名与质量规则 |
| `src/store.rs` | 数据目录、DPAPI 加解密、原子写入、`ProfileStore`、`Settings`/`SettingsStore` |
| `src/engine.rs` | `Engine`/`EngineConfig`/`EngineStatus`/`CoreEvent` 与状态机 |
| `examples/dshow_probe.rs` | DirectShow 探针（list / capture / errors） |
| `examples/duty_bench.rs` | Active 推理节拍（4/5 fps × 1/2 线程）CPU/延迟实测 |
| `tests/*.rs` | 存储/姓名/数据目录/ORT 缺失/模型依赖测试 |

## 构建与测试

仓库不提交 `.cargo/config.toml`：普通机器直接使用 cargo 默认源（crates.io）或你所在网络配置的镜像。如需离线/内网构建，请在本机仓库外自行准备 cargo 镜像配置（例如通过 `--config <你的配置文件>` 或环境变量注入），不要把本机配置文件写入仓库。

```powershell
cd crates/boss-core
cargo test --offline
cargo build --release --offline
```

> `--offline` 要求依赖已在本地 cargo 缓存中；有网络或首次构建时去掉 `--offline` 即可。

模型依赖测试（需要 ONNX Runtime DLL + 两个 ONNX 模型；公开领域人像素材目录用 `BOSS_DETECTOR_FACES_DIR` 指定）：

```powershell
$env:BOSS_DETECTOR_ORT_DLL   = "<onnxruntime.dll 路径>"
$env:BOSS_DETECTOR_DET_MODEL = "<SCRFD model.onnx 路径>"
$env:BOSS_DETECTOR_REC_MODEL = "<w600k_mbf model.onnx 路径>"
$env:BOSS_DETECTOR_FACES_DIR = "<人像素材目录>"
cargo test --release --offline --test models -- --nocapture
```

未设置上述变量时 `tests/models.rs` 两个用例打印 `SKIP model test: ...` 并直接通过。测试内容：真实模型学习与同人/异人相似度（同人 > 平衡阈值 0.32、异人 < 宽松阈值 0.25）、无人脸/多脸/超大/非法图片拒绝、模型缺失/损坏报错；以及「Mock 相机 + 真实模型 + 引擎」的端到端告警（`AlertTriggered`）。

## 公开 API 概览

所有类型均可从 crate 根导入（`use boss_core::*;`）。

### 1) 一次性初始化（ONNX Runtime 与模型）

```rust
use boss_core::*;
use std::path::Path;

init_ort(Path::new("C:/app/resources/ort/onnxruntime.dll"))?; // 每进程一次，重复调用为 no-op
let det = Path::new("C:/app/resources/models/detection/model.onnx");
let rec = Path::new("C:/app/resources/models/recognition/model.onnx");
let match_cfg = MatchConfig::default();
let mut engine = FaceEngine::new(det, rec, 640, 2)?; // det_size=640, intra-op=2
```

- ONNX Runtime 用 **1.20.1 win-x64**（`onnxruntime.dll` 11.0 MiB + `onnxruntime_providers_shared.dll` 22 KB；1.31.0 也能加载但 DLL 16.5 MiB）；用 `ort::init_from` 动态加载，DLL 路径由宿主传入，不硬编码。
- 进程内只允许一个 ORT Environment：`init_ort` 的失败结果也会被缓存，因此应在启动时调用一次并处理错误。
- 模型路径由调用方传入。文件不存在 → `CoreError::Model { path, detail: "model file not found" }`；文件损坏/不是 ONNX → `CoreError::Model { path, detail: "load model: ..." }`；DLL 缺失/加载失败 → `CoreError::Runtime`。错误文本包含路径，便于界面提示。
- 模型来源与 SHA256（immich-app/buffalo_s）：SCRFD-500M `2,524,817 B` `5e4447f5…b4ea3a`；w600k_mbf `13,616,099 B` `9cc6e4a7…9eb4f`。许可提示：InsightFace 预训练权重通常限非商业研究用途，商用分发前需更换模型或取得授权。

### 2) 学习照片与档案

```rust
// 1) 校验姓名：去首尾空格、1–30 字符、不与其他档案重名（编辑时用 except_name 保留自己的名字）。
let store = ProfileStore::open_default()?; // 默认 %LOCALAPPDATA%\BossDetector，可用 BOSS_DETECTOR_DATA_DIR 覆盖
let existing = store.existing_names();
let name = validate_name("  张三 ", &existing, None)?; // Err: NameEmpty / NameTooLong / DuplicateName

// 2) 逐张学习（1–10 张）：JPG/PNG/BMP/WebP、单张 ≤20MB、按 EXIF 方向转正、必须恰好 1 张人脸。
let bytes = std::fs::read("boss.jpg")?;
let photo = learn_photo(&bytes, &mut engine, &match_cfg)?;
//    Err(NoFace) / Err(MultipleFaces { count }) / Err(PhotoTooLarge) / Err(InvalidPhoto)
//    photo.quality.warnings 可能含 FaceTooSmall / Blurry / LowDetScore（仅警告，不阻止保存）
//    photo.thumbnail_jpeg 是 112×112 对齐人脸的 JPEG；photo.embedding 是 512 维归一化特征

// 3) 组成档案并加密保存（最多 10 张；原始照片不落盘，只保存特征 + 最近一张缩略图）。
let mut profile = Profile::new(name, profile::now_unix_ms());
profile.add_photo(&photo, profile::now_unix_ms())?; // 第 11 张 → Err(TooManyPhotos { max: 10 })
store.save(&profile)?;
```

`ProfileStore`：

| 方法 | 说明 |
|---|---|
| `new(dir)` / `open_default()` | 指定目录 / 使用 `data_dir()` |
| `save(&Profile)` | JSON → DPAPI(CurrentUser, 固定 entropy) → 原子写入 `profiles/<id>.bin`（临时文件 + `MoveFileExW(REPLACE_EXISTING|WRITE_THROUGH)`）|
| `load(id)` | 不存在 → `ProfileNotFound`；DPAPI/JSON 损坏或版本不符 → `CorruptProfile { id, detail }` |
| `list()` | `ProfileList { profiles: Vec<ProfileSummary>, corrupt: Vec<CorruptProfile> }`，按姓名排序；单个坏文件不影响列表，UI 可提示并 `delete(id)` 重置 |
| `delete(id)` | 删除密文文件；不存在 → `ProfileNotFound` |
| `name_taken(name, except_id)`、`existing_names()` | 重名校验辅助 |

档案 id 只允许 `[a-z0-9-]{1,64}`（`generate_profile_id` 生成 `p{ms:x}-{pid:x}-{seq:x}`）；含 `..`、斜杠或大写的 id 一律 `InvalidProfileId`，不能逃出数据目录。

`Profile` 字段：`id, name, created_at_ms, updated_at_ms, embeddings: Vec<Vec<f32>>, thumbnail_jpeg: Option<Vec<u8>>`；`ProfileSummary`：`id, name, created_at_ms, updated_at_ms, photo_count, thumbnail_jpeg`。

### 3) 设置

```rust
let settings_store = SettingsStore::open_default()?;
let s = settings_store.load()?; // 文件不存在 → 默认值；JSON 损坏 → Err(CoreError::Settings)
// 旧版 settings.json 缺少较新的时间/语言字段时按字段默认值加载（#[serde(default)]），无需迁移。
settings_store.save(&Settings { sensitivity: Sensitivity::Strict, ..s })?;

// 换算为引擎/匹配参数（带下限与关系保护，见下）：
let tuning: EngineTuning = settings.engine_tuning();  // scan / active_exit / deep_idle / heartbeat（毫秒）
let match_cfg: MatchConfig = settings.match_config(); // leave_cooldown_ms / confirm_window_ms
```

`Settings` 字段（`settings.json` 明文；全部可选，旧文件缺字段按默认值加载）：

| 字段 | 默认 | 界面范围 | 说明 |
|---|---|---|---|
| `sound_enabled` | `true` | — | 提示音开关（Tauri 播放/静音） |
| `sensitivity` | `Balanced` | Strict/Balanced/Loose | 匹配灵敏度；运行中 `Engine::set_sensitivity` 即时生效 |
| `autostart` | `false` | — | 仅持久化；由 Tauri 层写入系统启动项 |
| `language` | `System` | `system`/`zh`/`en` | 界面语言偏好；核心只持久化，Tauri 壳层据此选择托盘/弹窗/对话框/状态文案语言 |
| `leave_cooldown_secs` | `30` | 5–300 | 重新布防冷却（目标离开多久后再次提醒） |
| `confirm_window_ms` | `1000` | 300–3000 | 命中确认窗口 |
| `scan_duration_secs` | `5` | 1–30 | 启动扫描时长 |
| `active_exit_after_secs` | `3` | 1–60 | Active 无活动多久转 Idle |
| `deep_idle_after_secs` | `300` | 30–3600 | Idle 多久转 DeepIdle；必须 > `active_exit_after_secs` |
| `heartbeat_secs` | `45` | 5–180 | Idle 心跳间隔 |
| `popup_auto_close_secs` | `10` | 3–60 | 提醒弹窗自动关闭；核心仅持久化，由 Tauri 弹窗使用 |

- `Settings::engine_tuning(&self) -> EngineTuning`：以 `EngineTuning::default()` 为底，替换 `scan_duration_ms`（clamp 1–30 s ×1000）、`active_exit_after_ms`（clamp 1–60 s ×1000）、`deep_idle_enter_after_ms`（clamp 30–3600 s ×1000；若 ≤ `active_exit_after_ms` 则强制为 `active_exit_after_ms + 1000`）、`heartbeat_ms`（clamp 5–180 s ×1000）；其余采样/fps/线程/阈值保持默认。
- `Settings::match_config(&self) -> MatchConfig`：以 `MatchConfig::default()` 为底，替换 `leave_cooldown_ms`（clamp 5–300 s ×1000）与 `confirm_window_ms`（clamp 300–3000）；`strict/balanced/loose/single_frame_high`（0.48/0.32/0.25/0.56）、`confirm_hits = 2` 等保持默认。
- 运行中应用：`Engine::set_timing(&settings)` 更新 matcher 冷却/确认窗口与上述 4 个 tuning 字段，不重启相机/引擎、不重置当前模式或 `alerted` 状态；`MatchState::set_timing(leave_cooldown_ms, confirm_window_ms)` 只改匹配 cfg（不改变 `alerted`，下一次 `update` 生效并按新窗口清理旧 hits）。`popup_auto_close_secs` 核心只存取，由 Tauri 弹窗读取。
- `LanguagePref`（crate 根导出 `boss_core::LanguagePref`）：`System`（跟随系统/界面语言，默认）/ `Zh` / `En`，序列化为小写 `"system"`/`"zh"`/`"en"`；反序列化容错：缺字段、`null`、未知字符串（如 `"fr"`）或其他 JSON 类型都回退 `System`，不会让整份 `settings.json` 解析失败。语言切换只改设置，不重启引擎。
- `autostart` 只持久化，由 Tauri 层负责写入系统启动项；`sound_enabled` 由 Tauri 层播放/静音提示音；`sensitivity` 可即时通过 `Engine::set_sensitivity` 生效。

### 4) 相机（DirectShow）

```rust
let status = probe_camera_status(); // 只枚举、不打开相机（启动状态页用；LED 不会亮）
match status {
    CameraStatus::Connected { name } => { /* 显示 name */ }
    CameraStatus::NoCamera => { /* 未连接 */ }
    CameraStatus::Busy => { /* 被占用 */ }
    CameraStatus::AccessDenied => { /* Windows 相机隐私权限 */ }
    CameraStatus::Error { message } => { /* 其他错误 */ }
}
// 打开第一台物理相机（自动跳过 Sharing Camera 等虚拟设备），1280×720 @30fps 请求：
let cam: Box<dyn FrameSource> = open_first_camera(1280, 720, 30)?;
```

- `CameraStatus` 的 serde JSON（`camera-status-changed` 事件负载）：`{"state":"connected","name":"Logitech BRIO"}`、`{"state":"no_camera"}`、`{"state":"busy"}`、`{"state":"access_denied"}`、`{"state":"error","message":"…"}`。
- 虚拟设备跳过规则（`camera::is_virtual_device`）：名称含 `Sharing Camera` / `virtual`，或显示名含 `root#image`、`\\?\root#`、`@device:sw:`（软件相机）。测试机 DirectShow 枚举顺序为 `Sharing Camera`(0, 虚拟) → `Logitech BRIO`(1, 物理)，所以必须按规则跳过，不能固定 index 0。
- 取流：强制采集引脚格式优先 MJPEG（失败依次尝试 RGB24、YUY2）→ `Sample Grabber` 输出 RGB24 → `Null Renderer`；Sample Grabber 运行在**回调模式**（`ISampleGrabberCB::BufferCB`，接口 vtable 与 COM 对象由本 crate 自声明/实现），回调仅在**有线程正在 `next_frame` 等待时**才把该帧 RGB24 拷入单槽（每次交付恰好一次拷贝），没有 waiter 时 `BufferCB` 只锁一次、计数并立刻返回（相机 30 fps 而引擎只采 5/2 fps，绝大多数帧零拷贝跳过）；`next_frame(timeout)` 基于条件变量带截止时间等待**调用之后到达的新帧**（不返回陈旧帧），**不再调用会无限阻塞的 `GetCurrentBuffer`**。`Frame::into_rgb24` 在引擎采样路径上直接取走 RGB24 缓冲区，再省一次 ~2.7 MB 拷贝。缓冲为 bottom-up DIB 时自动翻转成 top-down RGB24（已用探针保存的 PNG 人工确认方向正确）。`stop()`/Drop 先置停止标志并唤醒等待者，再 `IMediaControl::Stop` 并释放回调。
- 超时与可中断：无帧/流停滞时 `next_frame(timeout)` 在 `timeout` 内返回 `CameraError::Timeout`；`stop()`（暂停/停止/退出时 drop 相机）会立即唤醒阻塞在 `next_frame` 的线程并返回 `DeviceLost("camera stopped")`；`Engine::pause/stop/shutdown/Drop` 均在有限时间内完成（有引擎级回归测试，使用只返回 Timeout 的「停滞相机」）。
- COM 初始化与生命周期：`dshow::ComGuard` 为**每线程 RAII**：`CoInitializeEx(MTA)` 成功后 drop 时 `CoUninitialize`；`RPC_E_CHANGED_MODE` 视为线程已有其他套间模式，直接使用但不反初始化。`list_devices` 在**整个函数**持有 guard：moniker 的枚举、`BindToStorage`/属性读取、`GetDisplayName` 以及 moniker 的释放（drop）全部发生在 `CoUninitialize` 之前，只把纯 Rust 数据（名称/路径/索引）返回给调用方；`DShowCamera::open` 把 guard 存为结构体字段（声明在最后，COM 接口全部释放后才 `CoUninitialize`），相机在其创建线程上使用和 drop。内部 `enumerate_monikers()` 不初始化 COM，调用方必须已持 guard。不再有进程级 `OnceLock`，后续线程都会初始化 COM。> 注：早期实现曾在 `enumerate_monikers()` 内部提前 drop guard，导致 `list_devices()` 在 COM 已反初始化后使用 moniker（真实相机路径 0xC0000005 崩溃，自测与 `dshow_live` 均复现）；已按上述方式修复并用真实 BRIO 验证（见下）。
- 掉线/拔线：`next_frame` 轮询 `IMediaEvent`，收到 `EC_DEVICE_LOST` / `EC_ERRORABORT` / `EC_STREAM_ERROR_STOPPED` 返回 `CameraError::DeviceLost`；引擎据此进入 `CameraLost` 并按退避重连。设备被其他程序占用、拒绝访问等映射为 `CameraError::{Busy, AccessDenied, NotFound, UnsupportedFormat, Other}`（`dshow::classify_dshow`）。
- 分辨率回退：`open_first_camera(1280,720,fps)` 打不开（如相机不支持该分辨率）时自动再尝试 `640×480`；成功则返回 640×480 相机，失败则返回首次错误（`CameraError` 区分 `UnsupportedFormat` 等）。
- 测试可注入 `FrameSource`：`MockFrameSource`（脚本化帧/错误）、`SharedFrameSource` + `SharedFrameHandle`（运行中改帧/注入错误）。

### 5) 检测引擎（Tray 后台检测）

```rust
let tuning = EngineTuning::default(); // 见下方参数表
let det_size = tuning.det_size;
let threads = tuning.intra_threads;
let config = EngineConfig {
    tuning,
    match_cfg: match_cfg.clone(),
    camera_factory: Box::new(|| camera::open_first_camera(1280, 720, 30)),
    analyzer_factory: Box::new(move || {
        Box::new(ModelAnalyzer::new(det, rec, det_size, threads, &MatchConfig::default()))
    }),
};
let handle = Engine::start(config, profile, settings, move |event: CoreEvent| {
    // 在 Tauri 层转发：engine-status-changed / camera-status-changed / alert-triggered
    println!("{}", serde_json::to_string(&event).unwrap());
})?;
handle.pause();           // 关闭相机（LED 熄灭），状态 Paused
handle.resume();          // 重新打开相机并执行 StartScan
handle.set_sensitivity(Sensitivity::Loose); // 即时生效
handle.set_timing(&settings); // 运行中即时应用时间设置（不重启相机/引擎、不重置状态）
handle.stop();            // 关闭相机、卸载模型、发出 Stopped，线程退出
handle.shutdown();        // stop + join（Drop 也会 stop+join）
```

`Engine` 方法：`start(config, profile, settings, handler) -> Result<Engine>`（档案无特征时返回 `EngineError`）、`pause()`、`resume()`、`stop()`、`shutdown()`、`set_sensitivity(Sensitivity)`、`set_timing(&Settings)`。命令经 channel 发送，最迟在下一个采样周期（≤约 100 ms）被处理；`handler` 在引擎线程内同步调用，请勿在其中阻塞。

`Engine::set_timing(&self, settings: &Settings)`：发送 `Command::SetTiming(settings)`，worker 调用 `settings.engine_tuning()` / `settings.match_config()` 更新 `scan_duration_ms`、`active_exit_after_ms`、`deep_idle_enter_after_ms`、`heartbeat_ms` 以及 `MatchState::set_timing(leave_cooldown_ms, confirm_window_ms)`；**不重启相机/引擎、不重置当前模式或 `alerted`/hits**，后续计时判断、冷却与确认窗口按新值生效（例如正在 StartScan 时缩短 scan 会按新时长退出；旧 `alerted` 不因 `set_timing` 本身解除）。`pause`/`resume` 不清除这些运行时 timing 值；重新 `Engine::start` 时由传入的 `settings` 重新计算。

#### 状态与采样（`EngineTuning` 默认值）

| 状态 | 进入 | 采样 | 推理 | 退出 |
|---|---|---|---|---|
| `StartScan` | 开始/恢复/相机恢复 | 15 fps | 5 fps（受限频节拍） | 约 5 s 后：最近 3 s 有运动/人脸 → Active，否则 Idle |
| `Idle` | StartScan 结束无活动 / Active 3 s 无活动 | 5 fps | 仅心跳：每 45 s 单帧 | 连续 5 分钟无运动 → DeepIdle；运动唤醒 → Active |
| `DeepIdle` | Idle 连续 5 分钟无运动 | 2 fps | 不运行；**默认卸载识别会话**（`unload_recognizer_in_deep_idle=true`，唤醒后首次推理重载） | 运动唤醒 → Active |
| `Active` | 运动唤醒 / StartScan 结束时仍活跃 | 15 fps | 5 fps（受限频节拍） | 3 s 无运动且未检出人脸 → Idle |
| `Paused` | `pause()`（用户暂停） | 无（相机关闭） | 无 | `resume()` → StartScan |
| `CameraLost` | 打开失败 / 取流错误 / 设备丢失 | 重试间隔 2 s → 5 s → 10 s（之后保持 10 s） | 无 | 重开成功 → StartScan |

- 运动门控：320×180 灰度帧差；单帧强变化（`mean_abs_diff ≥ strong_mean` 或 `changed_ratio ≥ strong_ratio`）立即唤醒；否则连续两帧弱变化唤醒。（`motion.rs`）
- 空闲自适应与回落：Idle 期间收集最多 24 个 Idle 帧的度量，调用 `MotionGate::recalibrate` 按噪声底抬高阈值（`strong_ratio = max(4×p99_ratio, 0.015)`、`strong_mean = max(2×max_mean, 5.95)` 等），只升不降到低于默认基线。为防长期运行阈值越抬越高：**Active→Idle 与 Idle→DeepIdle 时各调用一次 `MotionGate::relax(0.5)`**，把高出默认基线的部分向基线收敛一半（`new = baseline + (current - baseline) × 0.5`，不会低于基线，且保持安全上限 strong_ratio ≤ 0.6 / weak_ratio ≤ 0.3 / strong_mean ≤ 60 / weak_mean ≤ 40）；每次新的检测会话（`begin_start_scan`：开始/恢复/相机恢复）把门控与阈值重置回默认基线。Idle 噪声底仍高时 recalibrate 会再次抬高。`MotionGate::relax(factor)`、`reset_thresholds()` 为公开 API。
- 匹配：每帧推理取「所有人脸 × 所有档案特征」余弦最大值；平衡/严格/宽松阈值见 `MatchConfig`；1 秒内 2 次命中确认，或单帧 ≥ 0.56 立即提醒；提醒后目标保持出现不会重复提醒。**重新布防（冷却）判定在每次 `MatchState::update` 处理当前观测之前、独立于本次是否 present**：若距 `last_target_seen` ≥ `leave_cooldown_ms`（默认 30 s）且处于已提醒状态，先清 `alerted`、清空确认 hits、置 `rearmed=true`，再处理本次相似度/确认/告警。这样目标离开后引擎进入 Idle（无推理、只有约 45 s 心跳）期间超过 30 s，返回时运动唤醒 Active 的**第一帧即使就是 present** 也能重新布防并在满足条件时再次提醒；同时，持续在场（正常推理间隔 << 30 s）会不断刷新 `last_target_seen`，不会重新布防也不会重复提醒；确认 hits 不跨重新布防复用。（`matcher.rs`；回归测试见 `rearm_after_idle_gap_*`、`continuous_presence_for_over_30s_*` 与引擎 `idle_gap_past_cooldown_rearms_and_alerts_again_on_return`）
- 线程：引擎一个线程（创建/持有/释放 DirectShow 相机都在该线程，每线程 COM RAII 在同一线程配对初始化/反初始化）；DirectShow 回调由系统流线程触发，只写入受 Mutex 保护的帧槽并 notify；ONNX Runtime `intra_threads`（默认 1）+ `inter_threads=1`，`parallel_execution=false`。不存在其他常驻工作线程。
- 有界/丢旧帧：SampleGrabber 回调把帧写入单槽（新帧覆盖旧帧），`next_frame` 只取最新一帧；没有无界队列。
- 加载失败：`FaceAnalyzer`/模型/ONNX Runtime 加载或推理失败在一个 StartScan 会话内只发**一次** `CoreEvent::EngineError { detail }`，随后该会话停止推理（不每帧忙重试，也不把失败当“无人脸”喂给 matcher/冷却）；下一次 StartScan（`resume`/重新 `start`/相机恢复）会清除错误并只重试一次加载。`ModelAnalyzer` 记住加载失败并快速返回同一错误，`unload()` 清空（含错误）以便新会话重试。`init_ort` 不再把首次失败永久缓存：失败返回 `CoreError::Runtime` 并记住最近错误信息，之后可再次调用重试（若 ONNX Runtime 已部分创建 environment，重试会返回 ORT 自己的 “only one environment” 错误，原样透传）；成功后才缓存。宿主应在收到 `EngineError` 时停止检测并向用户展示错误。

#### 事件（`CoreEvent`，serde JSON）

`CoreEvent` 使用 `#[serde(tag = "event", rename_all = "snake_case")]`：

| 事件 | JSON 形状示例 | 说明 |
|---|---|---|
| engine-status-changed | `{"event":"engine_status_changed","state":"monitoring","profile_id":"p…","profile_name":"张三","mode":"active"}` | `state`: `stopped` / `monitoring` / `paused` / `camera_lost`；`mode`: `start_scan`/`idle`/`deep_idle`/`active`；`paused` 含 `reason`；`camera_lost` 含 `retrying`（第几次）与 `next_retry_ms` |
| camera-status-changed | `{"event":"camera_status_changed","state":"connected","name":"Logitech BRIO"}` | `state`: `connected`/`no_camera`/`busy`/`access_denied`/`error`；`error` 含 `message` |
| alert-triggered | `{"event":"alert_triggered","profile_id":"p…","profile_name":"张三","similarity":0.61,"at_unix_ms":1798…,"kind":"high_confidence"}` | `kind`: `high_confidence` 或 `confirmed_hits`；Tauri 层据此弹置顶窗并按 `settings.sound_enabled` 播提示音 |
| engine-error | `{"event":"engine_error","detail":"…"}` | 不致命（例如分析器失败）；只记录/展示，不包含图像 |

`EngineStatus` 单独序列化时同样带 `state` 标签（`{"state":"monitoring",…}`、`{"state":"stopped"}`）。

#### 参数表（`EngineTuning` / `MatchConfig` 默认值）

> 当 `Engine::start` 配合 `Settings` 使用时：`scan_duration_ms`、`active_exit_after_ms`、`deep_idle_enter_after_ms`、`heartbeat_ms` 取自 `Settings::engine_tuning()`，`leave_cooldown_ms`/`confirm_window_ms` 取自 `Settings::match_config()`（含上文 `Settings` 一节的 clamp 与 `deep > active_exit` 保护）；下表其余字段（采样 fps、`inference_fps`、线程、阈值、`confirm_hits` 等）保持默认。

| 字段 | 默认 | 依据 |
|---|---|---|
| `scan_duration_ms` | 5000 | 默认 5 s 启动扫描 |
| `active_exit_after_ms` | 3000 | 默认 3 s 无活动转 Idle |
| `deep_idle_enter_after_ms` | 300000 | 默认 5 分钟无活动转 DeepIdle |
| `heartbeat_ms` | 45000 | 30–60 s 范围，默认 45 s |
| `idle_fps` / `deep_idle_fps` / `active_capture_fps` | 5 / 2 / 15 | 运动仿真与响应性 |
| `inference_fps` | 5.0 | `duty_bench`：1 线程 5 fps = 23–25% 单核（2 线程 4–5 fps = 74–105%，超预算）；采集 15 fps 保响应 |
| `reconnect_backoff_ms` | [2000, 5000, 10000] | 2 s → 5 s → 10 s 退避 |
| `unload_recognizer_in_deep_idle` | **true** | 实测 DeepIdle 私有内存 132.14 MB > 120 MB 预算（ONNX 会话常驻）；进入 DeepIdle 时 `analyzer.unload()` 释放会话，运动唤醒后首次推理 `ensure_loaded()` 重载（模型冷加载 0.2–0.4 s，远低于 1.5 s 唤醒预算）；设为 false 可换更快的唤醒 |
| `det_size` / `intra_threads` | 640 / 1 | det 640 最省；`duty_bench`：1 线程 23–25% 单核 vs 2 线程 74–105%（4–5 fps），为守 30% 预算默认 1 线程 |
| `frame_wait_ms` / `stall_timeout_ms` | 80 / 2000 | 通用帧源超时与停滞判定（DirectShow 另有设备丢失事件） |
| `min_face_px` | 24 | 捕获像素短边；更小的脸不参与匹配 |
| `det_score_thresh` / `nms_thresh` | 0.5 / 0.4 | 检测阈值 / NMS 阈值 |
| `confirm_hits` / `confirm_window_ms` / `leave_cooldown_ms` | 2 / 1000 / 30000 | 默认 1 s 内 2 次命中 / 30 s 冷却 |
| `strict` / `balanced` / `loose` / `single_frame_high` | 0.48 / 0.32 / 0.25 / 0.56 | **临时校准**（7 身份、33 张、76 同人对、452 异人对；异人最大 0.184）。样本不足，需用用户照片与实拍重标定 |

## Tauri 适配层对接建议

| 应用命令 | 核心调用 |
|---|---|
| `get_camera_status` / `refresh_camera` | `probe_camera_status()`（只枚举，不打开相机） |
| `add_photos` | 每次 `learn_photo(&bytes, &mut FaceEngine, &MatchConfig::default())`；`FaceEngine` 可懒加载并在学习会话结束后 drop；返回 `embedding`/`thumbnail_jpeg`(可转 data URL)/`quality` |
| `save_profile` | `validate_name(name, &store.existing_names(), editing_id)` → `Profile::new` / `add_photo` → `store.save`；清空原始照片字节 |
| `list_profiles` | `store.list()`（返回 `profiles` + `corrupt`；坏档案提示并允许 `delete`） |
| `delete_profile` | 若为该目标先 `Engine::stop()`，再 `store.delete(id)` |
| `start_detection` | `init_ort`（启动时已做）→ `Engine::start(config, profile, settings, handler)`；handler 内 `app.emit("engine-status-changed"|"camera-status-changed"|"alert-triggered", payload)` 或发 `CoreEvent` JSON |
| `stop_detection` / `pause_detection` / `resume_detection` | `handle.stop()` / `handle.pause()` / `handle.resume()` |
| `get_engine_status` | 由 Tauri 层缓存最近一次 `CoreEvent::EngineStatusChanged`（初始 `Stopped`） |
| `get_settings` / `update_settings` | `SettingsStore::load/save`；`sensitivity` 变化同时 `handle.set_sensitivity`；若引擎在运行，保存后调用 `handle.set_timing(&settings)`（传入 core 的 `boss_core::Settings`）即时应用 7 项时间设置，无需重启检测；`popup_auto_close_secs` 由 Tauri 弹窗读取用于自动关闭 |

提醒：引擎进入检测模式后主窗口被销毁，`Engine` 句柄与事件回调需放在 Tauri 的 managed state（如 `Mutex<Option<Engine>>`）；`Engine` 是 `Send`，可在命令线程调用方法。`camera-status-changed` 在暂停时不会自动发 `no_camera`（相机只是关闭，设备仍可枚举）。

## 数据目录与隐私

- 默认 `%LOCALAPPDATA%\BossDetector`；`BOSS_DETECTOR_DATA_DIR` 非空时覆盖（测试用）。
- `profiles/<id>.bin`：DPAPI（CurrentUser + 固定 entropy `BossDetector-profile-v1`）加密的 JSON，包含姓名、时间、512 维特征列表、112×112 JPEG 缩略图；不保存原始照片。
- `settings.json`：明文设置，无生物特征。
- 原子写入：临时文件 + `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`；失败时清理临时文件并返回带上下文的 IO 错误。
- 损坏处理：DPAPI 解密失败、JSON 解析失败、版本不符都变成 `CorruptProfile`（`list()` 报告，`load()` 报错），不崩溃；UI 可 `delete(id)` 重置。
- 不联网；库内无日志输出；错误字符串只含路径/HRESULT 等安全内容，不含像素或特征。

## DirectShow 验证（2026-12-29，测试机）

探针 `examples/dshow_probe.rs`，设备为当前连接的 **Logitech BRIO**（VID_046D&PID_085E；C920 当前离线）：

- 枚举：`Sharing Camera`(index 0, 虚拟, `@device:pnp:\\?\root#image#0000#…`) → `Logitech BRIO`(index 1, 物理, `@device:pnp:\\?\usb#vid_046d&pid_085e…`)；`is_virtual_device` 正确标记。
- **1280×720 @30fps，10 s**：打开 1044 ms，首帧 275 ms；按 30 fps 节拍读取 301 次，唯一帧 268（26.8 fps）；唯一帧间隔 p50 33.24 ms / p95 66.81 ms / max 67.57 ms；协商 1280×720 RGB24 stride 3840、flip=true；平均亮度 125.06；无流错误。
- **640×480 @30fps，10 s**：打开 1049 ms，首帧 271 ms；读取 301 次，唯一帧 260（26.0 fps）；间隔 p50 33.40 ms / p95 67.00 ms / max 93.50 ms；stride 1920；无流错误。
- 画面方向：保存 `dshow_frame_720p.png` / `dshow_frame_640x480.png` 并人工查看，方向正确（bottom-up 翻转生效）。
- 错误路径（`dshow_probe errors`）：不存在的设备 index 99 → `NoCamera`；正常打开 640×480；**同一相机被第一个图占用时第二个图在 `IMediaControl::Run` 失败 `0x800705AA`（ERROR_NO_SYSTEM_RESOURCES），映射为 `Busy`**；第一个图释放后重开成功。
- 未实测：C920 实机、实体拔线/重插（依赖 `IMediaEvent` 的 `EC_DEVICE_LOST`/`EC_ERRORABORT`/`EC_STREAM_ERROR_STOPPED`，代码路径已实现，需实机拔线复测）、其他程序占用时的驱动差异。

媒体帧率约 30 fps（间隔 p50 33 ms），按 30 fps 节拍读取时偶发读到重复缓冲（p95 约 67 ms），因此唯一帧率约 26–27 fps；引擎按 15/5/2 fps 采样时读到的总是最新缓冲帧（最多滞后一个相机帧周期）。

## 实测与预算（`duty_bench`）

**连续负载（初始基准）**：SCRFD-500M + w600k_mbf，ORT 1.31.0，2 核 4 线程 i7-7600U，det 640：单帧 52–63 ms（2 线程）/ 74 ms（1 线程）；det 960：88–93 ms（2 线程）。工作集 83–86 MB（det 640）/ 114–116 MB（det 960），峰值 ≤136 MB。ORT 1.20.1 与 1.31.0 速度相当，DLL 小 5.4 MB（11.0 vs 16.5 MiB）→ 采用 1.20.1。

**`duty_bench`（`examples/duty_bench.rs`；ORT 1.20.1，det 640，1280×720 帧内 1 张人脸，每档 8 s，机器无其他编译）**：

| intra_threads | 目标 fps | 推理次数 | 单帧耗时 mean / p95 (ms) | 进程 CPU（%单核） | 工作集 (MB) | 私有 (MB) |
|---|---|---|---|---|---|---|
| 1 | 4 | 33 | 66.9 / 81.0 | **24.8** | 81.2 | 80.8 |
| 1 | 5 | 41 | 64.0 / 72.8 | **23.3** | 80.5 | 96.4 |
| 2 | 4 | 33 | 52.4 / 57.2 | **73.7** | 80.1 | 95.8 |
| 2 | 5 | 41 | 53.0 / 56.6 | **104.6** | 80.4 | 80.9 |

结论：**2 线程在 4–5 fps 下已超出 Active ≤30% 单核预算（74–105%），1 线程为 23–25%（p95 耗时 73–81 ms，仅比 2 线程慢约 12 ms）**。因此 `EngineTuning` 默认 `intra_threads = 1`、`inference_fps = 5.0`、`det_size = 640`、采集 15 fps 但推理限频（依据是本表实测）。CPU 数值只含「推理 + 帧内存读取」，不含 DirectShow 取流 / RGB24 翻转 / 320×180 灰度（估计 Active 15 fps 下约 5–7% 单核）与弹窗，**端到端预算需实机测量**。

- Idle CPU 估算：320×180 灰度+帧差 2.29 ms/帧@720p → 5 fps 约 1.15% 单核；DeepIdle 2 fps 约 0.46%；另加 DirectShow 读取/翻转（每帧约 1–2 ms，按 5/2 fps 采样约 0.5–1%）→ 预计值守 ≤5%、深度休眠 ≤2% 可达成（需实机测量验证）。
- 内存：duty_bench 工作集约 80 MB（det 640，含 1280×720 帧）；最坏情况 116 MB 工作集 / ≤136 MB 峰值，低于 250 MB 活跃峰值预算；DeepIdle 卸载识别会话默认开启（见参数表）。模型加载 0.19–0.27 s（1.20.1 未单独计时，加载耗时在 duty_bench 的 `load_ms` 中）。
- 真实模型测试（`cargo test --release --test models`，ORT 1.20.1）：同人相似度 **0.8100**，异人 **-0.0190**（平衡阈值 0.32 / 宽松 0.25）；Mock 相机 + 真实模型 + 引擎端到端告警相似度 **0.9704**，`AlertTriggered` 正常送达。
- DirectShow 探针：720p 打开 1044 ms、首帧 275 ms、10 s 内唯一帧 26.8 fps；640×480 打开 1049 ms、首帧 271 ms、唯一帧 26.0 fps（详见上一节）。
- 阈值（临时校准，未在视频/戴眼镜/低光/目标本人上验证）：严格 0.48 / 平衡 0.32 / 宽松 0.25；单帧高置信 0.56；平衡档 1 s 内 2 次命中确认。需用用户照片与实拍重标定。
- 值守/深度休眠/活跃的完整端到端 CPU、内存、唤醒→弹窗 p95（目标 ≤1.5 s）与 30 分钟静止测试需在实机上测量。

### 性能优化与实测（真实 BRIO，release 构建，2026-12-29）

改动：
1. **DirectShow 按需拷贝**：`FrameSink` 仅在有线程 `next_frame` 等待时才把当帧 RGB24 拷入单槽（每次交付恰好一次拷贝），没有 waiter 时 `BufferCB` 只加锁/计数并立即返回（相机 30 fps，引擎只采 5/2 fps）；`next_frame` 只返回等待之后到达的新帧。`Frame::into_rgb24` 让引擎直接取走 RGB24 缓冲，去掉每采样一次额外的 ~2.7 MB clone。超时/stop 唤醒/无阻塞语义与既有测试保持不变。
2. **DeepIdle 默认卸载识别会话**：`EngineTuning.unload_recognizer_in_deep_idle` 默认 `true`；进入 DeepIdle 时 `ModelAnalyzer::unload()` 释放 ONNX 会话，运动唤醒后首次推理重载（`ensure_loaded`）。`unload()` 同时清除加载错误缓存，重试语义不变。

实测（`examples/idle_bench.rs`：真实 Logitech BRIO 1280×720@30、真实 SCRFD + w600k_mbf、`intra_threads=1`、dummy 档案；两次运行 20s/20s 与 15s/15s+graph-only 10s；CPU% = 进程 CPU 时间 ÷ 墙钟，单核百分比；测试期间无其他构建）：

| 指标 | 旧版（30 min 静止） | 当前探针（release） | 预算 | 结论 |
|---|---|---|---|---|
| Idle CPU（5 fps 门控、无推理） | 20.59% | 21.67%（20 s）/ 23.16%（15 s） | ≤5% | **未达** |
| DeepIdle CPU（2 fps 门控、无推理） | 18.70% | 19.57%（20 s）/ 21.54%（15 s） | ≤2% | **未达** |
| DeepIdle 私有内存（卸载后） | 132.14 MB | **43.39–43.84 MB**（15 s/20 s 两次） | ≤120 MB | **达成** |
| 仅 DirectShow 图：打开并运行 30 fps、**0 次 `next_frame`** | — | **17.66%** | — | **根因** |
| 冷模型重载（DeepIdle 唤醒代理） | — | 84.1 ms / 102.3 ms | 唤醒整体 p95 ≤1.5 s | 重载部分达标 |
| 采样增量（Idle − DeepIdle） | 1.9% | 约 1.6% | — | 按需拷贝生效 |

结论与原因：
- **内存目标达成**：DeepIdle 卸载识别会话后私有内存从旧版的 132 MB 降到约 43–44 MB（探针 Idle 段 42.6 → 108.5 MB 的上升与期间发生 Active 唤醒、推理加载模型一致；DeepIdle 段 43–44 MB 表明卸载生效且该段无唤醒/重载）。模型冷重载 0.08–0.10 s，远低于 1.5 s 唤醒预算。
- **Idle/DeepIdle CPU 未达标，原因不在采样/拷贝或 ONNX**：仅打开 DirectShow 图并让相机 1280×720@30 连续运行、完全不调用 `next_frame`，进程已消耗 **17.66%** 单核（图内 MJPEG 解码 + RGB24 转换在相机帧率下持续运行）。该图侧基线本身就超过 DeepIdle ≤2% 与 Idle ≤5% 预算；当前实现已消除原先 BufferCB 每帧 2.7 MB 拷贝与 next_frame clone（Idle−DeepIdle 增量约 1.6%，符合 5 fps vs 2 fps 的采样工作），但要达标必须改变取流方式（见下），不属于本轮时间盒内的安全改动。
- 可行的后续方案（需单独立项并重新验证）：(a) 采集引脚改为 **MJPG 直通**（图内不解码/不转 RGB24），仅在采样时刻解码（Idle 5 fps / DeepIdle 2 fps，可按 320×180 缩小解码），图侧成本约 1–2%，解码成本随采样率下降；Active 15 fps 解码 + 5 fps 推理需重测 ≤30%；(b) Idle/DeepIdle 时降低相机/图的帧率或分辨率（重建/暂停图会影响唤醒延迟，需实测）；(c) 与用户重新协商预算。当前实现保持 30 fps 连续取流与超时/stop 唤醒语义不变。
- 探针含机器其余负载；Active ≤30% 与完整 30 min 值守以新包实测为准。

## 限制与已知偏差

- **相机**：测试机当前是 Logitech BRIO（C920 未连接）；只验证了 BRIO 的 DirectShow 720p/480p 取流，未验证 C920 实机、实体拔线、被其他程序占用等路径（`dshow_probe errors` 可复现并补录）。用户暂停/相机丢失后，重连依赖 `camera_factory` 重新打开第一台物理相机。
- **DirectShow 采流策略**：回调模式 + 单槽有界队列 + 条件变量超时（`next_frame` 不会因无帧无限阻塞）；设备掉线依靠 `IMediaEvent` 事件识别，静默停滞由 `next_frame` 超时（引擎 2 s 停滞判定）转为 CameraLost。实体拔线/重插仍需人工复测（无法在自动化环境中物理拔线）；自动化回归覆盖无帧超时、停止唤醒、重复开停、回调 COM 引用计数与多线程枚举。
- **COM**：`ComGuard` 每线程 RAII（MTA）；若调用线程已处于其他 COM 套间（`RPC_E_CHANGED_MODE`）则沿用且不反初始化。`DShowCamera` 必须在创建它的线程上 drop（引擎线程即如此）。
- **阈值**：0.48/0.32/0.25/0.56 只是在 7 个公众人物静态照片上的临时校准，未在视频帧、戴眼镜、低照度、真实目标上验证；不得据此宣称识别精度达标。建议用用户提供的 1–10 张单人照与实机画面重标定。
- **CPU 预算**：单帧推理在 2 核 4 线程 CPU 上约 52–93 ms（2 线程），Active 逐帧 10–15 fps 无法满足 30% 单核预算；因此引擎把采集（15 fps）与推理（5 fps 默认）解耦。是否达标以 `duty_bench` 与实机测量为准。
- **质量阈值**：`FACE_TOO_SMALL_PX=80`、`BLUR_SCORE_LOW=60`、`LOW_DET_SCORE=0.6` 为经验值，只产生警告，不阻止保存；模糊度是 112×112 对齐图上的拉普拉斯方差。
- **EXIF**：使用 `image` crate 的 `ImageDecoder::orientation` + `DynamicImage::apply_orientation`；已用合成的 orientation=6 JPEG 单测覆盖，未覆盖全部 8 种方向的实拍样本。
- 模型许可：InsightFace 预训练权重通常限非商业研究用途，商用分发前需更换模型或取得授权；本库不改变许可。

## 测试清单

| 测试文件 / 模块 | 覆盖 | 需要模型/相机 |
|---|---|---|
| `tests/store_and_profiles.rs` | DPAPI 往返与篡改拒绝、档案保存/读取/列表/原子覆盖/删除、明文不落盘、损坏档案报告与删除、非法 id、设置默认值/往返/部分字段/损坏、**7 项时间设置默认值与往返、缺新字段的旧 settings.json 加载默认、engine_tuning/match_config 换算与 clamp（含 deep ≤ active_exit → active_exit+1 s）**、**`LanguagePref` 默认 System/小写序列化往返（zh/en/system）、旧 JSON 缺 `language` → System 且其余字段保留、未知/null/非字符串回退 System 不失败、保存后重载保持**、姓名与重名校验 | 否 |
| `tests/data_dir.rs` | 默认数据目录与 `BOSS_DETECTOR_DATA_DIR` 覆盖、默认 store 跟随覆盖 | 否 |
| `tests/ort_missing.rs` | ORT DLL 缺失的明确 Runtime 错误（独立进程） | 否 |
| `tests/models.rs` | 真实模型学习、同人/异人相似度、无人脸/多脸/超大/非法图片、模型缺失/损坏报错、Mock 相机 + 真实模型端到端告警 | 是（环境变量控制，自动 SKIP） |
| `src/motion.rs` 测试 | 首帧 Init、强变化立即唤醒、弱变化两帧确认、连续计数重置、噪声底自适应只升不降、**relax 按比例向默认基线回落（不低基线、不超安全上限、可收敛到基线，自定义低于基线的配置不被动）、reset_thresholds**、灰度公式 | 否 |
| `src/matcher.rs` 测试 | 1 s 内两帧确认、跨窗口不确认、单帧高置信、目标停留不重复、离开 30 s 重新布防（absent 帧旧用例不回归）、**Idle 无推理 >30 s 后首次 present 重新布防（高置信单帧立即告警 / 普通两帧确认且不复用旧 hits）、持续 present 70 s 不重新布防不重复告警、30 s 边界含等号**、未提醒不布防、灵敏度切换、reset、**`set_timing` 更新冷却/确认窗口（不改变当前 alerted；缩短冷却后按新冷却重新布防；新窗口清理旧 hits）** | 否 |
| `src/engine.rs` 测试 | **分析器失败/模型加载失败只发一次 EngineError 且不每帧重试（analyze/ensure 调用计数=1），resume 新会话重试一次并恢复告警；仅返回 Timeout 的停滞相机下 pause/stop/shutdown(join) 均 <2 s 有界**；假时钟状态机：StartScan→Idle→DeepIdle、运动唤醒 Active、Active→Idle、扫描期运动、告警事件字段、低于阈值不告警、相机丢失与 10/20/40 退避、打开失败退避序列、暂停关相机/恢复重开新扫描/停止、DeepIdle 卸载分析器与唤醒重载、停滞判定、真实线程 start/pause/resume/stop、**告警→离开→Idle（心跳未发生）→>cooldown 后返回并运动唤醒，首次推理即 present 仍再次告警（第二次为两帧确认）**、**`Command::SetTiming` 更新 tuning 四字段与 matcher（不重开相机、不重置 alerted；新 scan/active_exit 生效；新 5 s 冷却后唤醒再告警）；真实线程 `Engine::set_timing` 运行中生效（10 min 扫描被缩短为 1 s）且 stop/shutdown 有界** | 否（Mock 相机 + Mock 分析器） |
| `src/camera.rs` 测试 | 虚拟设备跳过、状态分类、RGB32→RGB24 转换、Mock 帧源脚本/回退 | 否 |
| `src/dshow.rs` 测试 | **FrameSink 无帧时按 timeout 返回 Timeout、stop 立即唤醒阻塞等待（30 s 等待被 stop 在 <3 s 内结束）、50 次启停无死锁、回调 COM 对象 QI/AddRef/Release 与 BufferCB；4 线程各自 ComGuard 并成功枚举设备；无 waiter 时 30 次 push 零拷贝且不保留旧帧（后续 next 超时而非返回旧帧）、waiter 到来只拷贝一帧并收到等待之后的新帧（跳过帧不泄漏为陈旧帧）、stop 后 push 不拷贝、回调 BufferCB 无 waiter 不拷贝/有 waiter 拷贝一次** | 否（枚举测试仅枚举设备，不打开相机） |
| `src/profile.rs` 测试 | 姓名规则（去空格/长度/CJK 字数/重名/编辑保留）、id 安全与唯一、10 张上限、质量警告 | 否 |
| `src/imgutil.rs` 测试 | PNG/BMP/WebP/JPEG 解码、非法/不支持格式拒绝、缩放与灰度尺寸、模糊度分离、JPEG 往返、EXIF orientation=6 | 否 |
| `src/face.rs` 测试 | 对齐恒等映射、2× 尺度映射到 112 模板、余弦/IoU、缺失模型错误 | 否（ORT 未初始化时的错误路径） |
| `src/config.rs` 测试 | 灵敏度往返、阈值有序 | 否 |

## 复现命令（examples）

```powershell
# DirectShow 探针
cargo run --release --example dshow_probe -- list
cargo run --release --example dshow_probe -- capture --index 1 --width 1280 --height 720 --fps 30 --seconds 10 --out .\dshow_frame_720p.png
cargo run --release --example dshow_probe -- capture --index 1 --width 640 --height 480 --fps 30 --seconds 10
cargo run --release --example dshow_probe -- errors --index 1

# Active 推理节拍 CPU/延迟（先设置模型环境变量，见“构建与测试”）
cargo run --release --example duty_bench -- --ort-dll <onnxruntime.dll 路径> `
    --det-model <detection model.onnx 路径> --rec-model <recognition model.onnx 路径> `
    --image <人像 jpg 路径> --fps 4,5 --threads 1,2 --seconds 10
```
