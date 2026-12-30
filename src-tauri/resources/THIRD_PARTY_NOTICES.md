# Boss Detector — 第三方组件与许可声明

本文件随安装包一起分发（位于 `resources/THIRD_PARTY_NOTICES.md`）。
更完整的依赖清单与许可全文见同目录 `resources/licenses/`（含 `THIRD_PARTY_NOTICES_SUPPLEMENT.md`、
`MIT.txt`、`Apache-2.0.txt`、`cargo-dependencies.md`、`npm-dependencies.md` 等，随安装包一并分发）。
Boss Detector 自身代码、界面、图标（眼睛 + 橙色提示点）与提示音（`alert.wav`）为本项目原创，
不含任何第三方商标素材。

## 1. 人脸检测模型：SCRFD-500M（`resources/models/detection/model.onnx`）

- 来源：`immich-app/buffalo_s`（Hugging Face）`detection/model.onnx`
  <https://huggingface.co/immich-app/buffalo_s/resolve/main/detection/model.onnx>
- 大小：2,524,817 字节
- SHA-256：`5e4447f50245bbd7966bd6c0fa52938c61474a04ec7def48753668a9d8b4ea3a`
- 上游：SCRFD（Sample and Computation Redistribution for Efficient Face Detection），权重源自
  InsightFace buffalo_s 模型包。
- 许可提示：InsightFace 预训练模型通常仅限非商业研究用途。本机个人使用无碍；如要商业分发，
  请更换许可兼容的模型或取得授权。

## 2. 人脸识别模型：ArcFace w600k_mbf（`resources/models/recognition/model.onnx`）

- 来源：`immich-app/buffalo_s`（Hugging Face）`recognition/model.onnx`
  <https://huggingface.co/immich-app/buffalo_s/resolve/main/recognition/model.onnx>
- 大小：13,616,099 字节
- SHA-256：`9cc6e4a75f0e2bf0b1aed94578f144d15175f357bdc05e815e5c4a02b319eb4f`
- 上游：InsightFace ArcFace（w600k_mbf，MobileFaceNet 主干，512 维特征）。
- 许可提示：同上，非商业研究用途；商业分发前需更换模型或取得授权。

## 3. ONNX Runtime 1.20.1（`resources/ort/onnxruntime.dll`、`resources/ort/onnxruntime_providers_shared.dll`）

- 来源：Microsoft ONNX Runtime 官方发布包 `onnxruntime-win-x64-1.20.1.zip`
  <https://github.com/microsoft/onnxruntime/releases/tag/v1.20.1>
- 文件与 SHA-256：
  - `onnxruntime.dll` — 11,569,696 字节 — `4cb41e89b8bf30578e1dd95e9c40292d61974a4bfcd666409302c4f0c5aa8ce0`
  - `onnxruntime_providers_shared.dll` — 22,048 字节 — `3b164f0019863266971843baca9551f015db7e502e2d9c4575f74c6a2bbbb78a`
- 许可：MIT License，全文见 `resources/licenses/onnxruntime-LICENSE.txt`；
  上游第三方声明见 `resources/licenses/onnxruntime-ThirdPartyNotices.txt`。

## 4. 应用框架（仅构建期依赖，运行时不随包分发源码）

- Tauri 2（MIT / Apache-2.0）、tauri-plugin-single-instance（MIT / Apache-2.0）、
  React 19（MIT）、Vite（MIT）、Rust 标准库与 `windows` crate（MIT / Apache-2.0）。
- 应用运行时使用系统自带的 WebView2 运行时（Microsoft Edge WebView2，非本项目分发）。

## 5. 提示音与图标

- `resources/alert.wav`（91,772 字节，SHA-256 `9289f48c391a90d50db367ea1dae1730987af104bbc8e4bf24e66564e99420f3`）：
  本项目自制合成提示音，无第三方采样。
- `icons/*`：本项目原创图标（深色圆角底、眼睛轮廓、橙色提醒点）；
  不含任何外部商标或素材。
