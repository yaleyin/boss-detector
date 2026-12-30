# Boss Detector 第三方组件与许可补充声明

> 适用产品版本：v0.2.0（2026-12-30 更新；依赖清单生成于 2026-12-29）
> 本补充声明配合 `src-tauri/resources/THIRD_PARTY_NOTICES.md`（模型、ONNX Runtime、提示音、图标）以及 `src-tauri/resources/licenses/onnxruntime-*` 使用，补齐应用框架、Rust crates 与 npm 前端依赖的许可信息。

## 1. 关键组件与许可原文

| 组件 | 版本 | 许可证 | 随附原文/位置 |
|---|---|---|---|
| Tauri | 2.12.7 | MIT OR Apache-2.0 | `tauri-LICENSE-MIT.txt`、`tauri-LICENSE-APACHE-2.0.txt` |
| tauri-plugin-single-instance | 2.5.5 | MIT OR Apache-2.0 | 同上（Tauri 标准双许可文本；完整清单见 `cargo-dependencies.md`） |
| windows crate（及 windows-* 系列） | 0.62.2 | MIT OR Apache-2.0 | `windows-license-mit.txt`、`windows-license-apache-2.0.txt` |
| React / React DOM | 19.3.1 | MIT | `react-LICENSE.txt`、`react-dom-LICENSE.txt` |
| Vite | 8.4.6 | MIT | `vite-LICENSE.md`（含其内置的第三方许可声明） |
| ONNX Runtime | 1.20.1 | MIT | `src-tauri/resources/licenses/onnxruntime-LICENSE.txt`、`onnxruntime-ThirdPartyNotices.txt` |
| 人脸检测/识别模型 | SCRFD-500M、ArcFace w600k_mbf（buffalo_s） | InsightFace 预训练权重通常限非商业研究 | `src-tauri/resources/THIRD_PARTY_NOTICES.md` |
| TypeScript、Vitest、Testing Library、jsdom、esbuild 等 | 见 npm 清单 | 见 `npm-dependencies.md` | 构建/测试期依赖；其许可证全文位于对应 npm 包内 |

## 2. 完整依赖清单（自动生成）

- **Rust（Windows x64 目标）**：`cargo-dependencies.md` —— 266 个包，依据 `cargo metadata --filter-platform x86_64-pc-windows-msvc --locked` 的输出整理；每个条目包含版本与声明的 SPDX 许可证（266 个均有声明）。包括 Tauri 依赖、Tauri 插件、`windows`/`windows-sys`、`ort`、图像/ONNX 等直接与传递依赖，以及构建期依赖。
- **npm / 前端**：`npm-dependencies.md` —— 99 个包，依据项目依赖锁定文件与各 npm 包的 `package.json`（版本与许可证字段）整理，含生产、构建与测试依赖；每个条目包含版本与许可证字段。
- **平台说明**：Cargo.lock 中还包含仅用于 Android/iOS/WASM/其他平台的条目，它们不进入 Windows x64 发行构建，因此未列入 Windows 目标清单；如需全平台清单，可使用 cargo-about 等工具基于完整 Cargo.lock 生成。

## 3. 标准许可证全文与其他许可证类型

- `MIT.txt` 与 `Apache-2.0.txt`：MIT 与 Apache License 2.0 的通用全文；其中 `MIT.txt` 的版权行使用通用占位说明，具体版权人见各上游包内 LICENSE 文件与上表关键组件原文。
- 依赖清单中同时存在 BSD-2-Clause、BSD-3-Clause、ISC、MPL-2.0、Unlicense、Zlib、BSL-1.0 等其他许可证类型；本补充未逐一复制这些许可证全文，使用/再分发前请以清单中的包名/版本到 crates.io 或 npm 对应包内核对原文。
- 说明：这是基于项目锁文件与包元数据自动生成的尽最大努力清单，不构成法律意见；正式商业分发前建议使用 SBOM/许可扫描工具（如 cargo-about、cargo-deny、pnpm licenses）生成并复核完整第三方声明。

## 4. 生成与复现

- 两份清单均依据项目依赖锁定文件（`Cargo.lock`、`pnpm-lock.yaml`）与对应版本依赖包的元数据（版本、声明的 SPDX 许可证）整理；Rust 清单按 Windows x64 目标过滤，不包含仅用于其他平台的依赖。
- 依赖或许可发生变更时，可在仓库根目录使用通用工具（如 cargo-about、cargo-deny、`pnpm licenses`）基于锁文件重新生成并比对。
- 随附的许可原文副本（如 Tauri、windows、React、Vite 的 LICENSE 文件）取自对应版本的上游发布包（crates.io / npm / 官方发布页）；关键组件版本见上表与依赖清单。

## 5. 模型与生物信息合规提示

- InsightFace buffalo_s 预训练权重通常仅限非商业研究用途；个人本机使用无碍，商业分发前必须更换许可兼容模型或取得授权。
- 人脸特征与缩略图属于敏感个人信息；本应用使用 Windows DPAPI 当前用户加密保存于本机，不联网、不上传。请仅在已获授权的场景使用，并允许数据主体依法删除其数据。
