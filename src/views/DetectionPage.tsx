import { useState } from "react";
import { IconPause, IconPlay, IconSettings, IconShield, IconStop } from "../components/Icons";
import { useI18n } from "../i18n";
import { errorText } from "../lib/api";
import { describeEngine } from "../lib/labels";
import type { CameraStatus, EngineStatus } from "../lib/types";

type Props = {
  engine: EngineStatus;
  camera: CameraStatus;
  onOpenPrivacy: () => Promise<void>;
  onPause: () => Promise<void>;
  onResume: () => Promise<void>;
  onStop: () => Promise<void>;
  onSettings: () => void;
  onBackHome: () => void;
};

// Detection panel: status only, never a live camera image.
export default function DetectionPage({
  engine,
  camera,
  onOpenPrivacy,
  onPause,
  onResume,
  onStop,
  onSettings,
  onBackHome,
}: Props) {
  const { t } = useI18n();
  const [busy, setBusy] = useState<"pause" | "resume" | "stop" | null>(null);
  const [error, setError] = useState<string | null>(null);
  const view = describeEngine(engine, camera, t);

  if (engine.state === "stopped") {
    return (
      <section className="page" aria-labelledby="detection-title">
        <h2 id="detection-title" className="page-title">
          {t("detection.stopped.title")}
        </h2>
        <p className="page-lead">{t("detection.stopped.lead")}</p>
        <div className="page-actions">
          <button type="button" className="btn btn-primary" onClick={onBackHome}>
            {t("detection.backHome")}
          </button>
        </div>
      </section>
    );
  }

  const run = async (kind: "pause" | "resume" | "stop", action: () => Promise<void>) => {
    setBusy(kind);
    setError(null);
    try {
      await action();
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  const cameraLostText =
    camera.state === "access_denied"
      ? t("detection.cameraLost.accessDenied")
      : camera.state === "busy"
        ? t("detection.cameraLost.busy")
        : camera.state === "connected"
          ? t("detection.cameraLost.connected")
          : t("detection.cameraLost.generic");

  return (
    <section className="page" aria-labelledby="detection-title">
      <div className="page-head">
        <div>
          <h2 id="detection-title" className="page-title">
            {t("detection.title")}
          </h2>
          <p className="page-lead">{t("detection.lead")}</p>
        </div>
        <button type="button" className="btn btn-ghost" onClick={onSettings}>
          <IconSettings size={16} />
          {t("common.settings")}
        </button>
      </div>

      <div className={`status-card status-${view.tone}`} aria-live="polite">
        <div className="status-card-head">
          <span className="status-dot" aria-hidden="true" />
          <span className="status-title">{view.title}</span>
        </div>
        <p className="status-desc">{view.description}</p>
        <dl className="status-grid">
          <dt>{t("detection.target")}</dt>
          <dd>{view.target ?? "—"}</dd>
          <dt>{t("detection.mode")}</dt>
          <dd>{t("detection.modeValue")}</dd>
        </dl>
      </div>

      {engine.state === "camera_lost" && (
        <div className="inline-warning inline-warning-row" role="status">
          <span>{cameraLostText}</span>
          {camera.state === "access_denied" && (
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => {
                setError(null);
                void onOpenPrivacy().catch((err) => setError(errorText(err)));
              }}
            >
              <IconShield size={15} />
              {t("camera.openPrivacy")}
            </button>
          )}
        </div>
      )}

      {error && (
        <p className="inline-error" role="alert">
          {error}
        </p>
      )}

      <div className="detection-actions">
        {view.canPause && (
          <button
            type="button"
            className="btn btn-primary btn-lg"
            disabled={busy !== null}
            onClick={() => void run("pause", onPause)}
          >
            <IconPause size={17} />
            {busy === "pause" ? t("detection.pauseBusy") : t("detection.pause")}
          </button>
        )}
        {view.canResume && (
          <button
            type="button"
            className="btn btn-primary btn-lg"
            disabled={busy !== null}
            onClick={() => void run("resume", onResume)}
          >
            <IconPlay size={17} />
            {busy === "resume" ? t("detection.resumeBusy") : t("detection.resume")}
          </button>
        )}
        {view.canStop && (
          <button
            type="button"
            className="btn btn-danger btn-lg"
            disabled={busy !== null}
            onClick={() => void run("stop", onStop)}
          >
            <IconStop size={17} />
            {busy === "stop" ? t("detection.stopBusy") : t("detection.stop")}
          </button>
        )}
      </div>

      <p className="fine-print">{t("detection.finePrint")}</p>
    </section>
  );
}
