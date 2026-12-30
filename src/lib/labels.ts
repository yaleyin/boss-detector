import type { TranslateFn } from "../i18n";
import type { CameraStatus, EngineMode, EngineStatus, PhotoStatus, Sensitivity } from "./types";

export const MAX_PHOTOS = 10;
export const MAX_NAME_CHARS = 30;

// All display strings are generated from the active dictionary: every helper takes the
// translation function returned by useI18n() so the UI re-renders when the language changes.

/** Guidance shown for disconnected camera states (shared by the first-run wizard and banner). */
export function cameraGuidance(status: CameraStatus, t: TranslateFn): string[] {
  switch (status.state) {
    case "connected":
      return [t("camera.guidance.connected")];
    case "no_camera":
      return [t("camera.guidance.no_camera.1"), t("camera.guidance.no_camera.2"), t("camera.guidance.no_camera.3")];
    case "busy":
      return [t("camera.guidance.busy")];
    case "access_denied":
      return [t("camera.guidance.access_denied.1"), t("camera.guidance.access_denied.2")];
    case "error":
      return [t("camera.guidance.error")];
  }
}

export function cameraTitle(status: CameraStatus, t: TranslateFn): string {
  switch (status.state) {
    case "connected":
      return t("camera.connected", { name: status.name });
    case "no_camera":
      return t("camera.no_camera");
    case "busy":
      return t("camera.busy");
    case "access_denied":
      return t("camera.access_denied");
    case "error":
      return t("camera.error", { message: status.message });
  }
}

export function photoStatusLabel(status: PhotoStatus, t: TranslateFn): string {
  switch (status) {
    case "ok":
      return t("photoStatus.ok");
    case "no_face":
      return t("photoStatus.no_face");
    case "multiple_faces":
      return t("photoStatus.multiple_faces");
    case "invalid_format":
      return t("photoStatus.invalid_format");
    case "too_large":
      return t("photoStatus.too_large");
    case "read_error":
      return t("photoStatus.read_error");
  }
}

export function modeLabel(mode: EngineMode, t: TranslateFn): { title: string; description: string } {
  switch (mode) {
    case "scanning":
      return { title: t("mode.scanning.title"), description: t("mode.scanning.description") };
    case "active":
      return { title: t("mode.active.title"), description: t("mode.active.description") };
    case "idle":
      return { title: t("mode.idle.title"), description: t("mode.idle.description") };
    case "deep_idle":
      return { title: t("mode.deep_idle.title"), description: t("mode.deep_idle.description") };
  }
}

export type EngineView = {
  tone: "ok" | "info" | "warn" | "danger";
  title: string;
  description: string;
  target: string | null;
  canPause: boolean;
  canResume: boolean;
  canStop: boolean;
};

export function describeEngine(engine: EngineStatus, camera: CameraStatus | undefined, t: TranslateFn): EngineView {
  switch (engine.state) {
    case "stopped":
      return {
        tone: "info",
        title: t("engine.stopped.title"),
        description: t("engine.stopped.description"),
        target: null,
        canPause: false,
        canResume: false,
        canStop: false,
      };
    case "monitoring": {
      const m = modeLabel(engine.mode, t);
      return {
        tone: engine.mode === "active" ? "ok" : "info",
        title: m.title,
        description: m.description,
        target: engine.profile.name,
        canPause: true,
        canResume: false,
        canStop: true,
      };
    }
    case "paused":
      return {
        tone: "warn",
        title: t("engine.paused.title"),
        description: t("engine.paused.description"),
        target: engine.profile?.name ?? null,
        canPause: false,
        canResume: true,
        canStop: true,
      };
    case "camera_lost": {
      // M-3: explain *why* the camera is unavailable instead of a generic reconnect message.
      const base = {
        tone: "danger" as const,
        target: engine.profile.name,
        canPause: false,
        canResume: false,
        canStop: true,
      };
      if (camera?.state === "busy") {
        return {
          ...base,
          title: t("engine.cameraLost.busy.title"),
          description: t("engine.cameraLost.busy.description"),
        };
      }
      if (camera?.state === "access_denied") {
        return {
          ...base,
          title: t("engine.cameraLost.accessDenied.title"),
          description: t("engine.cameraLost.accessDenied.description"),
        };
      }
      if (camera?.state === "error") {
        return {
          ...base,
          title: t("engine.cameraLost.error.title"),
          description: t("engine.cameraLost.error.description", { message: camera.message }),
        };
      }
      if (camera?.state === "connected") {
        return {
          ...base,
          title: t("engine.cameraLost.connected.title"),
          description: t("engine.cameraLost.connected.description"),
        };
      }
      return {
        ...base,
        title: t("engine.cameraLost.generic.title"),
        description: t("engine.cameraLost.generic.description"),
      };
    }
  }
}

export function sensitivityOptions(t: TranslateFn): { value: Sensitivity; label: string; description: string }[] {
  return [
    { value: "strict", label: t("sensitivity.strict.label"), description: t("sensitivity.strict.description") },
    { value: "balanced", label: t("sensitivity.balanced.label"), description: t("sensitivity.balanced.description") },
    { value: "lenient", label: t("sensitivity.lenient.label"), description: t("sensitivity.lenient.description") },
  ];
}
