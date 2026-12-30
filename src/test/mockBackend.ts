import type {
  AlertInfo,
  CameraStatus,
  CorruptProfileInfo,
  EngineStatus,
  PhotoAnalysis,
  PhotoScenario,
  ProfileSummary,
  Settings,
} from "../lib/types";

type Handler = (event: { payload: unknown }) => void;

const SVG = "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciPjwvc3ZnPg==";

/** Defaults matching the shell's adapter::Settings and the documented time settings. */
export function defaultSettings(): Settings {
  return {
    sound: true,
    sensitivity: "balanced",
    autostart: false,
    language: "system",
    leave_cooldown_secs: 30,
    confirm_window_ms: 1000,
    scan_duration_secs: 5,
    active_exit_after_secs: 3,
    deep_idle_after_secs: 300,
    heartbeat_secs: 45,
    popup_auto_close_secs: 10,
  };
}

// In-memory test double for jsdom UI tests. It speaks the same command names, argument
// names (camelCase for flat command args) and event payloads as the real Tauri shell.
export class MockBackend {
  camera: CameraStatus = { state: "connected", name: "Logitech BRIO" };
  photoScenario: PhotoScenario = "ok";
  engine: EngineStatus = { state: "stopped" };
  profiles: ProfileSummary[] = [];
  corrupt: CorruptProfileInfo[] = [];
  engineError: string | null = null;
  settings: Settings = defaultSettings();
  /** System UI language reported by get_system_language; tests may switch it to "en". */
  systemLanguage: "zh" | "en" = "zh";
  /** When set, the next update_settings call throws this error (used by rollback tests). */
  updateSettingsError: string | null = null;
  nextPicked: string[] = [];
  privacyOpened = 0;
  updateSettingsCalls: Settings[] = [];
  /** Every invoked command name in order, so tests can assert state re-fetches. */
  invokeCalls: string[] = [];
  private pending = new Set<string>();
  private seq = 0;
  private currentProfileId: string | null = null;
  private listeners = new Map<string, Set<Handler>>();

  reset() {
    this.camera = { state: "connected", name: "Logitech BRIO" };
    this.photoScenario = "ok";
    this.engine = { state: "stopped" };
    this.profiles = [];
    this.corrupt = [];
    this.engineError = null;
    this.settings = defaultSettings();
    this.systemLanguage = "zh";
    this.updateSettingsError = null;
    this.nextPicked = [];
    this.privacyOpened = 0;
    this.updateSettingsCalls = [];
    this.invokeCalls = [];
    this.pending = new Set();
    this.seq = 0;
    this.currentProfileId = null;
  }

  listen(event: string, handler: Handler): () => void {
    let set = this.listeners.get(event);
    if (!set) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(handler);
    return () => {
      set?.delete(handler);
    };
  }

  emit(event: string, payload: unknown) {
    const set = this.listeners.get(event);
    if (!set) return;
    for (const handler of [...set]) handler({ payload });
  }

  addProfile(profile: ProfileSummary) {
    this.profiles.push(profile);
    return profile;
  }

  makeProfile(id: string, name: string): ProfileSummary {
    return this.addProfile({
      id,
      name,
      feature_count: 3,
      photo_count: 3,
      created_at: "2026-12-29 10:00",
      updated_at: "2026-12-29 10:00",
      thumbnail: null,
    });
  }

  triggerAlert() {
    if (this.engine.state !== "monitoring") throw new Error("演示提醒仅在检测进行中可用");
    const info: AlertInfo = {
      profile_id: this.engine.profile.id,
      profile_name: this.engine.profile.name,
      time: "14:32:05",
      similarity: 0.93,
    };
    this.emit("alert-triggered", info);
  }

  /// Simulates a fatal runtime engine error: the session stops and a readable error is emitted.
  failEngine(message: string) {
    this.engineError = message;
    this.engine = { state: "stopped" };
    this.currentProfileId = null;
    this.emit("engine-error", { message });
    this.emit("engine-status-changed", this.engine);
  }

  /// Simulates the camera becoming unavailable while monitoring (with the given camera status).
  setCameraLost(camera: CameraStatus, profileName = "张伟") {
    this.camera = camera;
    this.emit("camera-status-changed", camera);
    this.engine = { state: "camera_lost", profile: { id: "p1", name: profileName }, retrying: true };
    this.emit("engine-status-changed", this.engine);
  }

  simulateCameraLost() {
    if (this.engine.state !== "monitoring") throw new Error("当前没有正在进行的检测");
    const profile = this.engine.profile;
    this.camera = { state: "no_camera" };
    this.emit("camera-status-changed", this.camera);
    this.engine = { state: "camera_lost", profile, retrying: true };
    this.emit("engine-status-changed", this.engine);
  }

  recoverCamera() {
    this.camera = { state: "connected", name: "Logitech BRIO" };
    this.emit("camera-status-changed", this.camera);
    if (this.engine.state === "camera_lost") {
      this.engine = { state: "monitoring", profile: this.engine.profile, mode: "scanning" };
      this.emit("engine-status-changed", this.engine);
    }
  }

  private analyze(path: string): PhotoAnalysis {
    const fileName = path.split(/[\\/]/).pop() ?? path;
    const dot = fileName.lastIndexOf(".");
    const ext = dot >= 0 ? fileName.slice(dot + 1).toLowerCase() : "";
    const id = `ph-${++this.seq}`;
    const base: PhotoAnalysis = {
      id,
      file_name: fileName,
      path,
      status: "ok",
      message: null,
      preview_data_url: SVG,
      crop_data_url: null,
      quality: null,
      face_count: null,
    };
    if (!["jpg", "jpeg", "png", "bmp", "webp"].includes(ext)) {
      return {
        ...base,
        status: "invalid_format",
        message: "仅支持 JPG / JPEG / PNG / BMP / WebP 格式",
        preview_data_url: null,
      };
    }
    switch (this.photoScenario) {
      case "ok":
        this.pending.add(id);
        return {
          ...base,
          crop_data_url: SVG,
          quality: { level: "good", issues: [] },
          face_count: 1,
        };
      case "no_face":
        return {
          ...base,
          status: "no_face",
          message: "未检测到人脸，请更换清晰的正面照片",
          face_count: 0,
        };
      case "multiple_faces":
        return {
          ...base,
          status: "multiple_faces",
          message: "检测到多张人脸，请提供仅包含目标人物的单人照",
          face_count: 2,
        };
      case "blurry":
        this.pending.add(id);
        return {
          ...base,
          crop_data_url: SVG,
          quality: { level: "warn", issues: ["照片偏模糊，可能影响识别效果"] },
          face_count: 1,
        };
      case "small_face":
        this.pending.add(id);
        return {
          ...base,
          crop_data_url: SVG,
          quality: { level: "warn", issues: ["人脸占画面比例过小，建议靠近镜头重新拍摄"] },
          face_count: 1,
        };
    }
  }

  async invoke(cmd: string, args?: Record<string, unknown>): Promise<unknown> {
    this.invokeCalls.push(cmd);
    switch (cmd) {
      case "get_app_info":
        return { backend: "core", version: "0.1.1-test", data_dir: "C:\\test-data" };
      case "get_corrupt_profiles":
        return this.corrupt.map((c) => ({ ...c }));
      case "get_engine_error":
        return this.engineError;
      case "clear_engine_error":
        this.engineError = null;
        return undefined;
      case "get_camera_status":
      case "refresh_camera":
        return this.camera;
      case "pick_photos": {
        const picked = this.nextPicked;
        this.nextPicked = [];
        return picked;
      }
      case "add_photos": {
        const paths = (args?.paths as string[] | undefined) ?? [];
        return paths.map((p) => this.analyze(p));
      }
      case "list_profiles":
        return this.profiles.map((p) => ({ ...p }));
      case "save_profile": {
        const raw = String(args?.name ?? "");
        const trimmed = raw.trim();
        const len = Array.from(trimmed).length;
        if (len === 0) throw new Error("请输入姓名（1–30 个字符）");
        if (len > 30) throw new Error("姓名不能超过 30 个字符");
        if (this.profiles.some((p) => p.name === trimmed)) {
          throw new Error("已存在同名档案，请换一个名字");
        }
        const ids = (args?.photoIds as string[] | undefined) ?? [];
        if (ids.length === 0) throw new Error("请至少添加一张可用的人脸照片");
        if (ids.some((id) => !this.pending.has(id))) {
          throw new Error("照片分析结果已失效，请重新选择照片");
        }
        const profile = this.makeProfile(`pf-${++this.seq}`, trimmed);
        profile.feature_count = ids.length;
        profile.photo_count = ids.length;
        profile.thumbnail = SVG;
        this.pending.clear();
        return { ...profile };
      }
      case "delete_profile": {
        const id = String(args?.id ?? "");
        this.profiles = this.profiles.filter((p) => p.id !== id);
        this.corrupt = this.corrupt.filter((c) => c.id !== id);
        if (this.currentProfileId === id) {
          this.currentProfileId = null;
          this.engine = { state: "stopped" };
          this.emit("engine-status-changed", this.engine);
        }
        return undefined;
      }
      case "start_detection": {
        const profileId = String(args?.profileId ?? "");
        const profile = this.profiles.find((p) => p.id === profileId);
        if (!profile) throw new Error("所选档案不存在，请重新选择");
        if (this.camera.state !== "connected") throw new Error("相机未连接，无法开始检测");
        this.currentProfileId = profile.id;
        this.engine = {
          state: "monitoring",
          profile: { id: profile.id, name: profile.name },
          mode: "scanning",
        };
        this.emit("engine-status-changed", this.engine);
        return this.engine;
      }
      case "pause_detection": {
        if (this.engine.state !== "monitoring") throw new Error("当前没有正在进行的检测");
        this.engine = {
          state: "paused",
          reason: "user",
          profile: this.engine.profile,
        };
        this.emit("engine-status-changed", this.engine);
        return this.engine;
      }
      case "resume_detection": {
        if (this.engine.state !== "paused") throw new Error("当前没有已暂停的检测");
        const profile = this.engine.profile ?? { id: "p1", name: "张伟" };
        this.engine = { state: "monitoring", profile, mode: "scanning" };
        this.emit("engine-status-changed", this.engine);
        return this.engine;
      }
      case "stop_detection": {
        this.currentProfileId = null;
        this.engine = { state: "stopped" };
        this.emit("engine-status-changed", this.engine);
        return this.engine;
      }
      case "get_engine_status":
        return this.engine;
      case "get_settings":
        return { ...this.settings };
      case "get_system_language":
        return this.systemLanguage;
      case "update_settings": {
        const next = { ...(args?.settings as Settings) };
        if (!["system", "zh", "en"].includes(String(next.language))) {
          throw new Error("未知的语言设置");
        }
        if (this.updateSettingsError) {
          throw new Error(this.updateSettingsError);
        }
        this.settings = next;
        this.updateSettingsCalls.push({ ...this.settings });
        return { ...this.settings };
      }
      case "open_camera_privacy_settings":
        this.privacyOpened += 1;
        return undefined;
      case "show_main":
      case "quit_app":
        return undefined;
      default:
        throw new Error(`unknown command: ${cmd}`);
    }
  }
}

export const mockBackend = new MockBackend();
