# Boss Detector

**English** | [简体中文](README.zh-CN.md)

Boss Detector is a Windows desktop app that learns a person from photos and monitors for them through your webcam in the background. When the target appears, a small alert pops up in the bottom-right corner of the screen. Detection does not show a live camera view, does not keep the original photos or video, and never uses the network.

## Features

- **Learn from photos** — import 1–10 clear single-person photos (JPG/JPEG, PNG, BMP, WebP; up to 20 MB each; EXIF orientation is corrected automatically). You can keep multiple person profiles, but each detection session monitors one target.
- **Background monitoring** — start detection and the main window closes to the system tray. The camera is sampled with motion-gated duty cycling (full-rate active capture, idle, and deep idle modes) so detection keeps running while the PC is otherwise idle.
- **Bottom-right alert** — a topmost, non-activating popup in the corner of the primary display ("Target detected: <name>" and the time) with an optional chime. It does not steal keyboard focus and does not appear in the taskbar.
- **Smart repeat handling** — a target that stays in view does not trigger repeated alerts. Once the target has been absent for the configured re-arm time, they can trigger a new alert when they return.
- **Seven timing settings** — adjust re-arm, confirmation window, start-up scan, idle/deep-idle transitions, idle heartbeat, and popup auto-close time from Settings; valid changes are applied to a running engine immediately, without restarting the camera.
- **Bilingual interface** — switch between **Follow system**, **中文**, and **English** under **Settings → Language / 语言**. The default follows the Windows display language. The change takes effect immediately in the main window, tray menu, alert popup, file dialogs, and messages; a popup that is already visible switches on the next alert.
- **Tray controls** — open the main window, pause or resume detection, stop detection, or quit from the tray menu. Pausing or stopping closes the camera and turns off its indicator light.
- **Local and private by design** — profiles are encrypted per Windows user with DPAPI, original learning photos are never copied into the data folder, detection frames are not saved, and the app makes no network requests.

## System requirements

- Windows 10 x64 (22H2 or later) or Windows 11 x64
- Microsoft Edge WebView2 Runtime (usually already installed with Windows / Microsoft Edge; if it is missing, the installer downloads it and the installation needs network access)
- A USB webcam exposed through DirectShow (the current release was mainly tested with a Logitech BRIO; a Logitech C920 is expected to work but is not yet fully verified)
- An x64 CPU; no GPU is required
- Installation is per-user and does not require administrator rights

## Download and install

Get the latest release from the [v0.2.0 release page](https://github.com/yaleyin/boss-detector/releases/tag/v0.2.0):

- Windows installer: `Boss.Detector_0.2.0_x64-setup.exe`
- Checksum file: `SHA256SUMS.txt` (attached to the release)

**SHA-256**

- `Boss.Detector_0.2.0_x64-setup.exe` — `8904222c87cbdb395b4394ccab12ff5160f8f531bad2428bbc0b7d321af9cc83` (22,037,586 bytes / 21.02 MiB)
- `boss-detector.exe` — `651af6e1b69f5ad472ea0c97b47056cd9eb8d8ba1c882076be2622a1b8520f33` (7,558,144 bytes / 7.21 MiB)

You can verify the downloaded installer in PowerShell before running it:

```powershell
Get-FileHash -Algorithm SHA256 "Boss.Detector_0.2.0_x64-setup.exe"
```

The installer is **not code-signed**, so Windows SmartScreen may show "Windows protected your PC". After checking the SHA-256 against the release, choose **More info → Run anyway**.

The installer:

- installs for the current user (no administrator rights required);
- automatically closes any running Boss Detector instance before installing or uninstalling, so an instance sitting in the tray does not block the update;
- shows its own interface in Simplified Chinese or English, chosen from the Windows display language;
- keeps your existing profiles and settings when upgrading from an earlier 0.1.x release.

## Quick start

1. Launch **Boss Detector** from the Start menu and confirm the camera is detected. This step only enumerates devices; it does not open the camera or turn on its indicator light.
2. In the learning wizard, choose 3–5 clear photos of the target person (front view, different angles and lighting; include glasses if they are worn daily). The app checks each photo for exactly one face and shows a cropped preview.
3. Name and save the profile, select it on the home page, and click **Start detection**.
4. The main window moves to the tray. When the target is confirmed, an alert pops up in the bottom-right corner; click the tray icon or use the tray menu to open the status panel, pause/resume, stop, or change settings.
5. Closing the main window does not quit the app; use **Quit** in the tray menu to exit.

Full instructions, the timing settings reference, data locations, uninstall steps, and troubleshooting:

- [User guide (English)](docs/user-guide.en.md)
- [用户指南（简体中文）](docs/user-guide.md)

## Privacy and security

- **Everything stays on this PC.** The app does not upload photos, embeddings, or detection frames, and it has no telemetry, no account system, no cloud sync, and no auto-updater.
- **Profiles are encrypted with Windows DPAPI** for the current Windows user. They are stored as `%LOCALAPPDATA%\BossDetector\profiles\<id>.bin` and cannot be decrypted directly by other Windows users on the same machine.
- **No original photos are kept.** Only the name, the encrypted face embedding, and a 112×112 cropped thumbnail are stored; learning photos are not copied into the data folder, and no snapshots or video of detection are written.
- **Logs are content-free.** `app.log` records status and error categories, never profile names, similarity scores, or images.
- **Uninstall does not delete your data.** Remove `%LOCALAPPDATA%\BossDetector` manually if you want to erase profiles, settings, and logs.
- Face embeddings and face images are sensitive personal data. Use the software only in situations where you have the right to do so.

## Known limitations

- **Background CPU usage is noticeable.** On the reference test machine (a 2-core/4-thread Intel Core i7-7600U laptop with 16 GB RAM, Windows 10 22H2, and a Logitech BRIO), single-core CPU usage was approximately 19.55% while idle, 17.82% in deep idle, and 34.24% while active, and cold start took about 2.5 seconds. Most of the idle cost comes from camera capture and 720p@30 decoding; this is a known trade-off in the current release.
- **One target per session.** Multiple profiles can be stored, but only one person is monitored at a time.
- **No liveness detection.** A printed photo or a face shown on a phone screen may trigger an alert.
- **Not fully verified yet:** Windows 11, the Logitech C920, real-world recognition accuracy, and the real auto-start entry have not been fully validated. Main testing was done on Windows 10 22H2 x64 with a Logitech BRIO.
- **Accuracy depends on your photos.** The default thresholds were calibrated on a small set of public sample portraits; masked faces, hats, sunglasses, backlighting, distance, and brief appearances are not guaranteed. Re-check accuracy with your own photos and adjust the sensitivity if needed.
- **The installer is unsigned**, so SmartScreen shows a warning.
- **The camera indicator stays on while monitoring.** Detection never turns the camera off between frames; only pausing, stopping, or quitting releases it.
- **Other boundaries:** no HEIC support, no offline WebView2 runtime bundled, no auto-update, no simultaneous multi-camera or multi-instance support.

## Build from source

Requirements:

- Windows 10/11 x64
- Visual Studio Build Tools with the C++ desktop workload
- Rust stable (MSVC toolchain)
- Node.js 24 LTS with pnpm; the Tauri CLI is a project dev dependency (`pnpm tauri ...`)
- WebView2 Runtime
- Network access for the first build (npm registry, crates.io, and the NSIS / WebView2 tooling that Tauri downloads during packaging)

The face models and ONNX Runtime DLLs are part of the repository under `src-tauri/resources/`; make sure they are present before building.

```powershell
pnpm install
pnpm test
pnpm build
cargo test --manifest-path crates/boss-core/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
pnpm tauri build
```

The build produces:

- `src-tauri/target/release/boss-detector.exe`
- `src-tauri/target/release/bundle/nsis/Boss Detector_0.2.0_x64-setup.exe`

For development, `pnpm tauri dev` starts the app with the Vite dev server. When running tests or development builds, you can set `BOSS_DETECTOR_DATA_DIR` to a scratch directory and `BOSS_DETECTOR_NO_AUTOSTART=1` to avoid touching real user data or the Windows startup entry.

## Repository structure

| Path | Contents |
|---|---|
| `src/` | React + TypeScript frontend: camera wizard, home, learning wizard, detection panel, settings, and the Chinese/English dictionaries |
| `src-tauri/` | Tauri 2 shell: commands and events, tray, native alert popup, single-instance handling, auto-start, resource loading, and packaging configuration |
| `src-tauri/resources/` | Bundled face models (SCRFD-500M, ArcFace w600k_mbf), ONNX Runtime DLLs, the original alert sound, and license texts |
| `crates/boss-core/` | Pure Rust core library: DirectShow camera capture, motion gating, face detection/recognition, matching, DPAPI profile store, and the engine state machine |
| `docs/` | User guide in Chinese and English |
| `licenses/` | Third-party license texts and generated Rust/npm dependency inventories |
| `README.md`, `README.zh-CN.md` | This document in English and Chinese |
| `CHANGELOG.md` | Release history |
| `LICENSE`, `THIRD_PARTY_NOTICES.md` | Project license and third-party notices |

## License and model notices

- The Boss Detector source code, user interface, icons, and alert sound are released under the **MIT License** — see [LICENSE](LICENSE).
- **The pretrained face models are not covered by the MIT License.** SCRFD-500M (detection) and ArcFace w600k_mbf (recognition) come from the InsightFace `buffalo_s` model package, whose pretrained weights are generally licensed for non-commercial research use only. Personal, local use is fine; **before any commercial distribution, replace them with license-compatible models or obtain authorization from the rights holders.** See [src-tauri/resources/THIRD_PARTY_NOTICES.md](src-tauri/resources/THIRD_PARTY_NOTICES.md).
- **ONNX Runtime 1.20.1** is distributed under the MIT License, with its upstream third-party notices — see `src-tauri/resources/licenses/onnxruntime-LICENSE.txt` and `src-tauri/resources/licenses/onnxruntime-ThirdPartyNotices.txt`.
- Other components: Tauri 2 and `tauri-plugin-single-instance` (MIT OR Apache-2.0), the `windows` crate (MIT OR Apache-2.0), React / React DOM (MIT), and Vite (MIT). The complete generated lists of Rust and npm dependencies are in [`licenses/cargo-dependencies.md`](licenses/cargo-dependencies.md) and [`licenses/npm-dependencies.md`](licenses/npm-dependencies.md); license texts and further notes are in [`licenses/`](licenses/).
- See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for the consolidated overview. Nothing in this repository is legal advice; where a term is unclear, the original license text in `licenses/` or the upstream package prevails.

## Feedback

- Bug reports and feature requests: [GitHub Issues](https://github.com/yaleyin/boss-detector/issues)
- Source code: [github.com/yaleyin/boss-detector](https://github.com/yaleyin/boss-detector)
- Releases: [github.com/yaleyin/boss-detector/releases](https://github.com/yaleyin/boss-detector/releases)
