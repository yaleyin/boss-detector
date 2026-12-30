import CameraNotice from "../components/CameraNotice";
import { useI18n } from "../i18n";
import type { CameraStatus } from "../lib/types";

type Props = {
  camera: CameraStatus;
  hasProfiles: boolean;
  onRefresh: () => Promise<void>;
  onOpenPrivacy: () => Promise<void>;
  onNext: () => void;
};

// First-run step 1: confirm the camera is available. Only enumerates devices; the camera
// is not opened until detection starts.
export default function CameraPage({ camera, hasProfiles, onRefresh, onOpenPrivacy, onNext }: Props) {
  const { t } = useI18n();
  const connected = camera.state === "connected";
  return (
    <section className="page" aria-labelledby="camera-page-title">
      <ol className="steps" aria-label={t("cameraPage.stepsLabel")}>
        <li className="step step-current">
          <span className="step-index">1</span>
          {t("cameraPage.step1")}
        </li>
        <li className="step">
          <span className="step-index">2</span>
          {t("cameraPage.step2")}
        </li>
        <li className="step">
          <span className="step-index">3</span>
          {t("cameraPage.step3")}
        </li>
      </ol>
      <h2 id="camera-page-title" className="page-title">
        {t("cameraPage.title")}
      </h2>
      <p className="page-lead">{t("cameraPage.lead")}</p>
      <CameraNotice camera={camera} onRefresh={onRefresh} onOpenPrivacy={onOpenPrivacy} />
      <div className="page-actions">
        <button type="button" className="btn btn-primary btn-lg" disabled={!connected} onClick={onNext}>
          {hasProfiles ? t("cameraPage.nextHome") : t("cameraPage.nextLearn")}
        </button>
        {!connected && <p className="hint">{t("cameraPage.nextDisabledHint")}</p>}
      </div>
      <p className="fine-print">{t("cameraPage.finePrint")}</p>
    </section>
  );
}
