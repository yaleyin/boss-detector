# Boss Detector User Guide (v0.2.0)

> Applies to Windows 10 22H2 x64 and Windows 11 x64. This release is unsigned; the installer file is `Boss.Detector_0.2.0_x64-setup.exe`, and SHA-256 checksums are provided in `SHA256SUMS.txt` attached to the [Releases page](https://github.com/yaleyin/boss-detector/releases). You can install directly over 0.1.x; saved profiles and settings are kept. This guide is also available in [简体中文](user-guide.md).

## 1. Before you install

- A Windows 10/11 x64 PC and a USB webcam (tested with a Logitech BRIO; other UVC cameras usually work; virtual cameras such as Sharing Camera are skipped automatically).
- **1–10 clear single-person photos** of the target person: 3–5 are recommended, covering front view and side angles in different lighting; include glasses if they are worn daily. Only JPG/JPEG, PNG, BMP, and WebP are supported; HEIC is not (convert it to JPG first). Each photo must be ≤20 MB.
- WebView2 Runtime: Windows 10/11 normally ships it with Microsoft Edge. If it is missing, the installer downloads and installs it, so the first installation needs network access.

## 2. Installation and first launch

1. Double-click `Boss.Detector_0.2.0_x64-setup.exe`. Installation is per-user and does not require administrator rights. The installer interface is shown in Simplified Chinese or English automatically according to the Windows display language. If Boss Detector is running (sitting in the tray), the installer first closes the running instance before overwriting files; start it again after installation.
2. **SmartScreen warning:** this release is not code-signed, so Windows may show "Windows protected your PC". After confirming that the installer comes from a trusted source, click **More info → Run anyway**.
3. After installation, launch **Boss Detector** from the Start menu.
4. On first launch you enter the "**Confirm the camera is available**" step: the page only enumerates camera devices and does not open the camera or turn on its indicator light.
   - Once "Camera connected: <device name>" is shown, click "**Next: learn the target person**".
   - If no camera is detected or it cannot be accessed: plug the camera in, close meetings or camera apps using it, and check that "Allow apps to access your camera" and "**Allow desktop apps to access your camera**" are both on under Windows Settings → Privacy → Camera. The app provides a shortcut button to open the camera privacy settings and a "Retry detection" button.

## 3. Learning the target person (from photos)

1. In the learning wizard, click to choose photos (multiple selection is allowed, 1–10 photos).
2. The app detects faces one by one and shows the cropped preview and any quality hints:
   - No face detected → choose a clearer front-facing photo.
   - Multiple faces detected → this release only accepts **single-person photos containing only the target**; crop the photo and try again.
   - Face too small, blurry, or low quality → choose a clearer photo.
   - Unsupported format or over 20 MB → convert the format or compress the photo.
3. Once every photo is confirmed, enter the person's name (1–30 characters; must not be empty; must not duplicate an existing profile) and save.
4. After saving you return to the home page with the new profile selected. You can keep using "Learn a new person" to save more profiles; **only one target can be selected per detection**.
5. Original learning photos are not copied into the application data folder; what is saved is the encrypted face embedding plus a 112×112 cropped thumbnail.

> Tip: use photos with the same glasses state as daily life; multiple angles improve recognition stability.

## 4. Starting detection

1. On the home page, select one target in the profile cards and click "**Start detection**".
2. Once detection starts, **the main window disappears from the taskbar**, leaving only an icon in the notification area; no live camera view is shown.
   - If the camera is disconnected, used by another program, or access is denied by Windows, the interface and tray show a corresponding message; a failure is never shown as "detecting".
   - Starting detection reopens the camera and performs an initial scan; some devices need 1–2 seconds to produce the first frame.
3. The camera indicator stays on during automatic monitoring (even when the image is static or the engine is in low-frame-rate sleep); this is required for continuous monitoring. Only "Pause detection / Stop detection / Quit" closes the camera and turns the indicator off.
4. To check status, click/double-click the tray icon or choose "Open main window" from the tray menu. This opens the detection panel (pause, resume, stop, and settings), without a camera view.
5. Closing the main window (×) does not quit the program: detection continues and the app stays in the tray. Use "Quit" in the tray menu to exit for good.

**Tray menu** (labels follow the selected interface language): Open main window, Pause detection / Resume detection, Stop detection, Quit.

## 5. Alert popup and alert rules

- When the target is confirmed in view, a topmost alert window pops up in the bottom-right corner of the primary display, showing "Target detected: <name>" and the time, and plays a chime (can be turned off in Settings).
- The popup does not take keyboard focus, does not appear in the taskbar, and shows no photos or camera image. By default it closes after about 10 seconds; adjust it to 3–60 seconds under "Settings → Time settings" (a new duration applies from the next popup).
- If the alert condition is met again while the popup is still visible, only the timer is reset — popups do not stack; the position and size stay the same.
- **Repeat alert rules:** the first confirmed appearance triggers one alert; a target that stays in view is not alerted again; after the target has been absent for the "re-arm after leaving" duration (default 30 seconds, adjustable to 5–300 seconds in time settings), a new appearance triggers another alert.
- Alerts are meant to draw attention and should not be the sole basis for security or attendance decisions.

## 6. Pause, resume, stop, and quit

- **Pause detection:** stops capture and closes the camera (indicator off); resuming reopens the camera and performs the initial scan again.
- **Stop detection:** closes the camera and returns to the normal interface; the session state ("continue detection?") is cleared (auto-start will no longer resume detection automatically).
- **Quit:** closes the camera and exits the program; if detection is still active at exit and "Launch at startup" is on, the next sign-in silently resumes detection of that target.
- If the camera is unplugged or taken by another program during detection, the app enters a back-off retry state ("Camera disconnected, reconnecting") and shows a message; once the camera is reconnected/released it continues automatically. If it cannot recover, stop detection and start again, or restart the app.

## 7. Settings

- **Language / 语言:** at the top of the Settings page; choose "Follow system / 中文 / English". The default is "Follow system", which follows the Windows display language (a Simplified Chinese system shows Chinese; other languages show English). The choice takes effect immediately — no restart and no need to reopen the camera; the main window, tray menu, alert popup, file dialogs, and error messages all switch to the selected language. An alert popup that is already visible is not redrawn and uses the new language from the next popup. The language setting does not overwrite sound, sensitivity, auto-start, or time settings.
- **Sound:** on by default; when off, alerts still pop up but are silent.
- **Sensitivity:** Strict / Balanced (default) / Loose. Higher sensitivity makes alerts more likely, and also makes it more likely that similar-looking people are mistaken for the target; adjust for your environment. The default thresholds were calibrated on limited public samples and do not guarantee accuracy in every situation.
- **Launch at startup:** off by default. When enabled, a startup entry is written under the current user's registry `HKCU\...\Run` (value name `BossDetector`, argument `--autostart`); after sign-in the rules above decide whether detection resumes automatically. Turning the switch off removes the app's startup entry. If company policy forbids startup entries, this feature may be unavailable.
- **Time settings** (7 items with the defaults below; values must be integers within range and take effect after clicking "Save time settings"; saving during detection applies immediately to the running engine without restarting or reopening the camera; the popup auto-close duration applies from the next popup):
  - **Re-arm after leaving:** seconds, 5–300, default 30. After the target has not been recognized for this long, a new appearance triggers another alert.
  - **Confirmation window:** milliseconds, 300–3000, default 1000. Within the window, 2 consecutive hits are required for confirmation; a single high-confidence frame can still alert immediately.
  - **Start-up scan duration:** seconds, 1–30, default 5. How long scanning stays active after detection starts/resumes or the camera recovers.
  - **Active to idle:** seconds, 1–60, default 3. Time without motion or faces before entering low-power idle.
  - **Enter deep idle:** seconds, 30–3600, default 300 (300 = 5 minutes; must be at least "Active to idle" + 5 seconds). After idling without motion for this long, the app enters deep idle, which significantly reduces memory use; motion wakes it automatically (the first wake reloads the recognition model, about 0.1 seconds).
  - **Idle heartbeat interval:** seconds, 5–180, default 45. How often a single frame is checked while idle.
  - **Popup auto-close:** seconds, 3–60, default 10. Applies from the next popup.
  - Note: recognition thresholds themselves are not changed here (they are set by the "Sensitivity" level); invalid values show an error in the form and are not saved. The error message follows the current interface language.

## 8. Data, privacy, and cleanup

- Data folder: `%LOCALAPPDATA%\BossDetector`. It contains: `profiles/<id>.bin` (name, embedding, and thumbnail encrypted with Windows DPAPI for the current user), `settings.json`, `session.json`, `app.log` (status/error log without images or embeddings), and `webview2/` (interface cache).
- The app **does not use the network, has no telemetry and no auto-update**, and never uploads photos, embeddings, or detection frames; original learning photos and detection video are not saved.
- Profiles and thumbnails are encrypted with Windows DPAPI for the current user: other Windows users on the same PC cannot decrypt them directly.
- Deleting a profile: select it on the home page and delete it (confirm in the app); the encrypted file for that profile is removed. Stop detection first if the profile being monitored is to be deleted.
- Uninstall: Settings → Apps → Installed apps → Boss Detector → Uninstall (or run the installer again and choose Uninstall). If the app is running, the uninstaller first closes the running instance; **the uninstaller does not delete personal profiles and settings under `%LOCALAPPDATA%\BossDetector`**. To remove everything, delete that folder manually after uninstalling.
- Use this software only where you are authorized to do so; face information is sensitive personal data.

## 9. FAQ

| Symptom | What to do |
|---|---|
| No camera detected after launch | Check the USB connection and reconnect; click "Retry detection". Do not disable the camera in Device Manager. |
| Camera connected but cannot open / reported busy or access denied | Close the Windows Camera app, Zoom/Teams/WeChat video, etc.; turn "Allow desktop apps to access your camera" off and on again in Windows privacy settings; then start detection again. |
| "Cannot read app state" at startup, blank window, or title bar only | Close and restart the app; if it persists, check `%LOCALAPPDATA%\BossDetector\app.log`. On first launch or during antivirus scans, the interface may take a few seconds longer to load. |
| Photo rejected | Use a clear single-person JPG/PNG/WebP with even lighting; crop photos with multiple faces; convert HEIC to JPG first. |
| No popup / rarely alerted after starting detection | First confirm the tray status is "Detecting" and the target faces the camera clearly; try higher sensitivity and add photos with glasses / different angles; low light or occlusion affects recognition. |
| Non-target person triggers an alert | Lower the sensitivity (Strict) and re-learn clearer, angle-consistent photos; if false alerts remain obvious, note the situation. |
| Popup disappears after a brief sound / cannot see the popup | Make sure the popup area in the bottom-right corner of the primary display is visible, and that the app is not blocked in Windows Focus Assist / notification settings; this release uses an in-app native popup and does not rely on the system notification center. |
| Auto-start does not work | Confirm "Launch at startup" is on in Settings; check Task Manager startup items or company policy; turn it off and on again to rewrite the startup entry. |
| Installer wants to download WebView2 or installs slowly | WebView2 is downloaded when missing; you can install Microsoft Edge WebView2 Runtime first and then install this app. |
| Remove the software and data completely | Uninstall the app, then delete `%LOCALAPPDATA%\BossDetector` manually. |

## 10. Scope and known limitations (current version 0.2.0)

- Only one target is monitored per detection (multiple profiles can be stored); simultaneous multi-target alerts are not supported.
- Only single-person photos of the target are accepted; automatic or manual face selection in group photos is not supported; HEIC is not supported.
- No liveness detection: printed photos or faces on phone screens may trigger alerts.
- Masks, hats, sunglasses, backlighting, distance, and very brief appearances are not guaranteed to be recognized; the default thresholds were calibrated on a small set of public sample portraits, and actual results need to be validated with your photos.
- During automatic monitoring (Idle/DeepIdle) the camera keeps capturing and its indicator stays on; "camera off, wake on motion" is not supported.
- The current release is unsigned, so SmartScreen may warn; no offline WebView2 runtime is bundled, so installation needs network access when it is missing.
- Pretrained face models are generally for non-commercial research use only; replace them with license-compatible models or obtain authorization before commercial distribution. See the [license notices](../THIRD_PARTY_NOTICES.md).
- Main testing has been done on Windows 10 22H2 x64; Windows 11, the Logitech C920, real-world accuracy, and the real auto-start entry have not yet been fully verified, and behavior may differ on other machines.

## 11. More information

- Project home and source code: <https://github.com/yaleyin/boss-detector>
- Releases and changelog: <https://github.com/yaleyin/boss-detector/releases>
- Issue tracker: <https://github.com/yaleyin/boss-detector/issues>
- Third-party notices overview: [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md); license texts and dependency inventories: [licenses/](../licenses/)
- Chinese user guide: [user-guide.md](user-guide.md)

> This guide corresponds to product version 0.2.0 (adds interface language switching and a bilingual installer; time settings and the installer closing running instances are described above). Minor UI or wording differences may exist between builds; the actual app prevails.
