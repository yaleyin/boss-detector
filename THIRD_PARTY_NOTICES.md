# Third-Party Notices / 第三方组件与许可声明

Boss Detector itself is released under the MIT License (see [LICENSE](LICENSE)). This file summarizes the third-party components that are part of, or are used to build, the application. It does not replace the original license texts; where anything here is ambiguous or incomplete, the original texts in [`licenses/`](licenses/) and `src-tauri/resources/licenses/`, or the upstream package, prevail.

Boss Detector 自身以 MIT License 发布（见 [LICENSE](LICENSE)）。本文件汇总随应用分发或用于构建的第三方组件。它不替代许可原文；如有不明确或不完整之处，以 [`licenses/`](licenses/)、`src-tauri/resources/licenses/` 中的原文或上游包为准。

## 1. Pretrained face models / 预训练人脸模型

**These model weights are NOT covered by the MIT License.** The application's own MIT license applies to its source code, not to the pretrained weights below. The weights come from the InsightFace `buffalo_s` model package; InsightFace pretrained models are generally restricted to non-commercial research use. Personal, local use is fine; before commercial distribution, replace the models with license-compatible ones or obtain authorization from the rights holders. The full notices shipped with the application are in [`src-tauri/resources/THIRD_PARTY_NOTICES.md`](src-tauri/resources/THIRD_PARTY_NOTICES.md).

**以下模型权重不在 MIT 许可范围内。** 本项目的 MIT 许可仅适用于自身代码，不适用于下列预训练权重。权重来自 InsightFace `buffalo_s` 模型包，InsightFace 预训练模型通常仅限非商业研究用途。个人本机使用无碍；商业分发前请更换许可兼容的模型或取得权利方授权。随应用分发的完整声明见 [`src-tauri/resources/THIRD_PARTY_NOTICES.md`](src-tauri/resources/THIRD_PARTY_NOTICES.md)。

| Model / 模型 | File in repository / 仓库内文件 | Upstream source / 来源 | License note / 许可提示 |
|---|---|---|---|
| SCRFD-500M face detection / 人脸检测 | `src-tauri/resources/models/detection/model.onnx` (2,524,817 bytes, SHA-256 `5e4447f50245bbd7966bd6c0fa52938c61474a04ec7def48753668a9d8b4ea3a`) | <https://huggingface.co/immich-app/buffalo_s/resolve/main/detection/model.onnx> | InsightFace pretrained weights; typically non-commercial research use only / 通常仅限非商业研究用途 |
| ArcFace w600k_mbf face recognition / 人脸识别 | `src-tauri/resources/models/recognition/model.onnx` (13,616,099 bytes, SHA-256 `9cc6e4a75f0e2bf0b1aed94578f144d15175f357bdc05e815e5c4a02b319eb4f`) | <https://huggingface.co/immich-app/buffalo_s/resolve/main/recognition/model.onnx> | Same as above / 同上 |

## 2. ONNX Runtime

- Component / 组件: ONNX Runtime 1.20.1 (CPU), `src-tauri/resources/ort/onnxruntime.dll` and `src-tauri/resources/ort/onnxruntime_providers_shared.dll`
- Source / 来源: <https://github.com/microsoft/onnxruntime/releases/tag/v1.20.1>
- License / 许可: MIT. License text: `src-tauri/resources/licenses/onnxruntime-LICENSE.txt`. Upstream third-party notices: `src-tauri/resources/licenses/onnxruntime-ThirdPartyNotices.txt`.
- 许可：MIT。许可见 `src-tauri/resources/licenses/onnxruntime-LICENSE.txt`；上游第三方声明见 `src-tauri/resources/licenses/onnxruntime-ThirdPartyNotices.txt`。

## 3. Application frameworks and libraries / 应用框架与库

| Component / 组件 | License / 许可 | License text or inventory / 原文或清单 |
|---|---|---|
| Tauri 2 | MIT OR Apache-2.0 | `licenses/tauri-LICENSE-MIT.txt`, `licenses/tauri-LICENSE-APACHE-2.0.txt` |
| tauri-plugin-single-instance | MIT OR Apache-2.0 | Same Tauri standard dual-license texts; exact entry in `licenses/cargo-dependencies.md` / 同上（Tauri 标准双许可文本；具体条目见 `licenses/cargo-dependencies.md`） |
| `windows` / `windows-*` crates | MIT OR Apache-2.0 | `licenses/windows-license-mit.txt`, `licenses/windows-license-apache-2.0.txt` |
| React / React DOM | MIT | `licenses/react-LICENSE.txt`, `licenses/react-dom-LICENSE.txt` |
| Vite | MIT | `licenses/vite-LICENSE.md` (includes its bundled third-party notices / 含其内置的第三方声明) |
| TypeScript, Vitest, Testing Library, jsdom, esbuild, etc. | See npm inventory / 见 npm 清单 | Build/test-time dependencies; licenses are in `licenses/npm-dependencies.md` and the respective packages / 构建与测试期依赖，见清单及对应包 |

The application uses the Microsoft Edge WebView2 runtime. When it is missing, the installer bootstraps it from Microsoft; this project does not itself redistribute the runtime. / 应用使用 Microsoft Edge WebView2 运行时；缺失时由安装程序引导安装，本项目本身不重新分发该运行时。

## 4. Dependency inventories / 依赖清单

- `licenses/cargo-dependencies.md` — Rust crates for the Windows x64 target, with version and declared license for each package.
- `licenses/npm-dependencies.md` — npm / frontend packages, with version and license for each package.
- `licenses/THIRD_PARTY_NOTICES_SUPPLEMENT.md` — supplementary notes and exact versions for the key components, in Chinese.

The inventories also list packages under other license families (for example BSD-2-Clause, BSD-3-Clause, ISC, MPL-2.0, Unlicense, Zlib, and BSL-1.0). Their full texts are not all reproduced in this repository; consult the respective package (crates.io / npm) or the corresponding upstream project for the original text. / 清单中还包含 BSD-2-Clause、BSD-3-Clause、ISC、MPL-2.0、Unlicense、Zlib、BSL-1.0 等其他许可类型的包，本仓库未逐一复制其全文；如需原文，请查阅对应包（crates.io / npm）或上游项目。

## 5. Original assets / 原创素材

- `src-tauri/resources/alert.wav` — alert chime synthesized by this project; no third-party samples. / 本项目自制的合成提示音，不含第三方采样。
- Application icon and interface icons — original works of this project; no third-party trademarks or icon sets. / 应用图标与界面图标为本项目原创，不含第三方商标或图标库。

## 6. Notes / 说明

These lists are a best-effort inventory based on the project's lock files and package metadata and are not legal advice. For a commercial release, generate and review a complete SBOM / license report (for example with cargo-about, cargo-deny, or `pnpm licenses`) before distribution. / 以上清单基于项目锁文件与包元数据尽力整理，不构成法律意见。商业发布前建议使用 SBOM / 许可扫描工具（如 cargo-about、cargo-deny、`pnpm licenses`）生成并复核完整第三方声明。
