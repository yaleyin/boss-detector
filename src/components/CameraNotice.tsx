import { useState } from "react";
import { useI18n } from "../i18n";
import { errorText } from "../lib/api";
import { cameraGuidance, cameraTitle } from "../lib/labels";
import type { CameraStatus } from "../lib/types";
import { IconRefresh, IconShield } from "./Icons";

type Props = {
  camera: CameraStatus;
  compact?: boolean;
  onRefresh: () => Promise<void>;
  onOpenPrivacy: () => Promise<void>;
};

// Camera status card / banner. Rendering only; all device checks happen in the backend.
export default function CameraNotice({ camera, compact, onRefresh, onOpenPrivacy }: Props) {
  const { t } = useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const connected = camera.state === "connected";

  const handleRefresh = async () => {
    setBusy(true);
    setError(null);
    try {
      await onRefresh();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(false);
    }
  };

  const handlePrivacy = async () => {
    setError(null);
    try {
      await onOpenPrivacy();
    } catch (err) {
      setError(errorText(err));
    }
  };

  const showGuidance = !(compact && connected);

  return (
    <section
      className={`camera-notice camera-notice-${camera.state}${compact ? " camera-notice-compact" : ""}`}
      aria-live="polite"
    >
      <div className="camera-notice-main">
        <span className="camera-dot" aria-hidden="true" />
        <div className="camera-notice-text">
          <h2 className="camera-notice-title">{cameraTitle(camera, t)}</h2>
          {showGuidance && (
            <ul className="camera-guidance">
              {cameraGuidance(camera, t).map((line) => (
                <li key={line}>{line}</li>
              ))}
            </ul>
          )}
        </div>
        <div className="camera-notice-actions">
          {!connected && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={handleRefresh}
              disabled={busy}
            >
              <IconRefresh size={15} />
              {busy ? t("camera.checking") : t("camera.recheck")}
            </button>
          )}
          {!connected && camera.state !== "error" && (
            <button type="button" className="btn btn-secondary btn-sm" onClick={handlePrivacy}>
              <IconShield size={15} />
              {t("camera.openPrivacy")}
            </button>
          )}
          {connected && compact && (
            <button
              type="button"
              className="btn btn-ghost btn-sm"
              onClick={handleRefresh}
              disabled={busy}
            >
              <IconRefresh size={15} />
              {busy ? t("camera.checking") : t("camera.recheck")}
            </button>
          )}
        </div>
      </div>
      {error && (
        <p className="inline-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
}
