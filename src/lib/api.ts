import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { Lang } from "../i18n";
import type {
  AlertInfo,
  AppInfo,
  CameraStatus,
  CorruptProfileInfo,
  EngineStatus,
  PhotoAnalysis,
  ProfileSummary,
  Settings,
} from "./types";

// Thin typed wrapper around Tauri commands (src-tauri/src/lib.rs). All UI code goes
// through this module, so swapping the backend needs no frontend changes.
export const api = {
  getCameraStatus: () => invoke<CameraStatus>("get_camera_status"),
  refreshCamera: () => invoke<CameraStatus>("refresh_camera"),
  addPhotos: (paths: string[]) => invoke<PhotoAnalysis[]>("add_photos", { paths }),
  saveProfile: (name: string, photoIds: string[]) =>
    invoke<ProfileSummary>("save_profile", { name, photoIds }),
  listProfiles: () => invoke<ProfileSummary[]>("list_profiles"),
  deleteProfile: (id: string) => invoke<void>("delete_profile", { id }),
  startDetection: (profileId: string) =>
    invoke<EngineStatus>("start_detection", { profileId }),
  stopDetection: () => invoke<EngineStatus>("stop_detection"),
  pauseDetection: () => invoke<EngineStatus>("pause_detection"),
  resumeDetection: () => invoke<EngineStatus>("resume_detection"),
  getEngineStatus: () => invoke<EngineStatus>("get_engine_status"),
  // Last fatal detection-session error (e.g. model/runtime load failure); null when none.
  getEngineError: () => invoke<string | null>("get_engine_error"),
  clearEngineError: () => invoke<void>("clear_engine_error"),
  getSettings: () => invoke<Settings>("get_settings"),
  updateSettings: (settings: Settings) => invoke<Settings>("update_settings", { settings }),
  // System UI language reported by the shell: "zh" | "en". Older shells without the
  // command fall back to Chinese so the interface still renders.
  getSystemLanguage: async (): Promise<Lang> => {
    try {
      const value = await invoke<string>("get_system_language");
      return value === "en" ? "en" : "zh";
    } catch {
      return "zh";
    }
  },
  getAppInfo: () => invoke<AppInfo>("get_app_info"),
  pickPhotos: () => invoke<string[]>("pick_photos"),
  openCameraPrivacySettings: () => invoke<void>("open_camera_privacy_settings"),
  getCorruptProfiles: () => invoke<CorruptProfileInfo[]>("get_corrupt_profiles"),
  showMain: () => invoke<void>("show_main"),
  quitApp: () => invoke<void>("quit_app"),
  onCameraStatus: (cb: (status: CameraStatus) => void): Promise<UnlistenFn> =>
    listen<CameraStatus>("camera-status-changed", (event) => cb(event.payload)),
  onEngineStatus: (cb: (status: EngineStatus) => void): Promise<UnlistenFn> =>
    listen<EngineStatus>("engine-status-changed", (event) => cb(event.payload)),
  onAlert: (cb: (alert: AlertInfo) => void): Promise<UnlistenFn> =>
    listen<AlertInfo>("alert-triggered", (event) => cb(event.payload)),
  onEngineError: (cb: (message: string) => void): Promise<UnlistenFn> =>
    listen<{ message: string }>("engine-error", (event) => cb(event.payload.message)),
};

/** Messaging with a human-readable string, matching the Rust CoreResult<T> errors. */
export function errorText(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}
