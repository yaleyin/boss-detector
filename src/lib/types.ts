// Data shapes shared with the Tauri shell (see src-tauri/src/adapter/mod.rs).

export type CameraStatus =
  | { state: "connected"; name: string }
  | { state: "no_camera" }
  | { state: "busy" }
  | { state: "access_denied" }
  | { state: "error"; message: string };

export type CameraScenario = CameraStatus["state"];
export type PhotoScenario = "ok" | "no_face" | "multiple_faces" | "blurry" | "small_face";

export type ProfileRef = { id: string; name: string };

export type EngineMode = "scanning" | "active" | "idle" | "deep_idle";

export type EngineStatus =
  | { state: "stopped" }
  | { state: "monitoring"; profile: ProfileRef; mode: EngineMode }
  | { state: "paused"; reason: string; profile?: ProfileRef }
  | { state: "camera_lost"; profile: ProfileRef; retrying: boolean };

export type Sensitivity = "strict" | "balanced" | "lenient";

export type LanguageSetting = "system" | "zh" | "en";

export type Settings = {
  sound: boolean;
  sensitivity: Sensitivity;
  autostart: boolean;
  /** Interface language preference: "system" follows the OS language; default "system". */
  language: LanguageSetting;
  /** Re-arm after leaving, seconds (5–300, default 30). */
  leave_cooldown_secs: number;
  /** Confirmation window, milliseconds (300–3000, default 1000). */
  confirm_window_ms: number;
  /** Initial scan duration, seconds (1–30, default 5). */
  scan_duration_secs: number;
  /** Active to standby, seconds (1–60, default 3). */
  active_exit_after_secs: number;
  /** Enter deep standby, seconds (30–3600, default 300; must be >= Active to standby + 5). */
  deep_idle_after_secs: number;
  /** Standby heartbeat interval, seconds (5–180, default 45). */
  heartbeat_secs: number;
  /** Alert popup auto-close, seconds (3–60, default 10; takes effect on the next popup). */
  popup_auto_close_secs: number;
};

export type CorruptProfileInfo = { id: string; detail: string };

export type ProfileSummary = {
  id: string;
  name: string;
  feature_count: number;
  photo_count: number;
  created_at: string;
  updated_at: string;
  thumbnail: string | null;
};

export type PhotoStatus =
  | "ok"
  | "no_face"
  | "multiple_faces"
  | "invalid_format"
  | "too_large"
  | "read_error";

export type QualityLevel = "good" | "warn";

export type PhotoQuality = { level: QualityLevel; issues: string[] };

export type PhotoAnalysis = {
  id: string;
  file_name: string;
  path: string;
  status: PhotoStatus;
  message: string | null;
  preview_data_url: string | null;
  crop_data_url: string | null;
  quality: PhotoQuality | null;
  face_count: number | null;
};

export type EngineErrorInfo = { message: string };

export type AlertInfo = {
  profile_id: string;
  profile_name: string;
  time: string;
  similarity: number | null;
};

export type AppInfo = {
  backend: string;
  version: string;
  data_dir: string;
};
