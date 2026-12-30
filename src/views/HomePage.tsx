import { useState } from "react";
import CameraNotice from "../components/CameraNotice";
import ConfirmDialog from "../components/Dialog";
import { IconPlay, IconPlus, IconTrash, IconWarning } from "../components/Icons";
import { useI18n } from "../i18n";
import { errorText } from "../lib/api";
import { formatDateTime } from "../lib/format";
import type { CameraStatus, CorruptProfileInfo, EngineStatus, ProfileSummary } from "../lib/types";

type Props = {
  camera: CameraStatus;
  profiles: ProfileSummary[];
  selectedId: string | null;
  engine: EngineStatus;
  notice: string | null;
  onSelect: (id: string) => void;
  onDelete: (id: string) => Promise<void>;
  onStart: (profileId: string) => Promise<void>;
  onLearn: () => void;
  onSettings: () => void;
  onRefreshCamera: () => Promise<void>;
  onOpenPrivacy: () => Promise<void>;
  corrupt: CorruptProfileInfo[];
  onResetCorrupt: (id: string) => Promise<void>;
};

export default function HomePage({
  camera,
  profiles,
  selectedId,
  engine,
  notice,
  onSelect,
  onDelete,
  onStart,
  onLearn,
  onSettings,
  onRefreshCamera,
  onOpenPrivacy,
  corrupt,
  onResetCorrupt,
}: Props) {
  const { t, lang } = useI18n();
  const [confirming, setConfirming] = useState<ProfileSummary | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [resetting, setResetting] = useState<CorruptProfileInfo | null>(null);
  const [resetBusy, setResetBusy] = useState(false);
  const [starting, setStarting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const connected = camera.state === "connected";
  const selected = profiles.find((p) => p.id === selectedId) ?? null;
  const startDisabled = !connected || !selected || engine.state !== "stopped" || starting;

  const hint = !connected ? t("home.hint.noCamera") : !selected ? t("home.hint.noTarget") : null;

  const handleStart = async () => {
    if (!selected) return;
    setStarting(true);
    setError(null);
    try {
      await onStart(selected.id);
    } catch (err) {
      setError(errorText(err));
      setStarting(false);
    }
  };

  const handleReset = async () => {
    if (!resetting) return;
    setResetBusy(true);
    setError(null);
    try {
      await onResetCorrupt(resetting.id);
      setResetting(null);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setResetBusy(false);
    }
  };

  const handleDelete = async () => {
    if (!confirming) return;
    setDeleting(true);
    setError(null);
    try {
      await onDelete(confirming.id);
      setConfirming(null);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setDeleting(false);
    }
  };

  return (
    <section className="page" aria-labelledby="home-title">
      <div className="page-head">
        <div>
          <h2 id="home-title" className="page-title">
            {t("home.title")}
          </h2>
          <p className="page-lead">{t("home.lead")}</p>
        </div>
        <div className="page-head-actions">
          <button type="button" className="btn btn-ghost" onClick={onSettings}>
            {t("common.settings")}
          </button>
          <button type="button" className="btn btn-secondary" onClick={onLearn}>
            <IconPlus size={16} />
            {t("home.learnNew")}
          </button>
        </div>
      </div>

      <CameraNotice
        camera={camera}
        compact
        onRefresh={onRefreshCamera}
        onOpenPrivacy={onOpenPrivacy}
      />

      {notice && (
        <p className="notice" role="status">
          {notice}
        </p>
      )}

      {corrupt.length > 0 && (
        <section className="corrupt-card" aria-labelledby="corrupt-title">
          <div className="corrupt-head">
            <IconWarning size={18} />
            <div>
              <h3 id="corrupt-title" className="corrupt-title">
                {t("home.corrupt.title")}
              </h3>
              <p className="corrupt-desc">{t("home.corrupt.desc")}</p>
            </div>
          </div>
          <ul className="corrupt-list">
            {corrupt.map((item) => (
              <li key={item.id} className="corrupt-item">
                <span className="corrupt-id">{item.id}</span>
                <span className="corrupt-detail" title={item.detail}>
                  {item.detail}
                </span>
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={() => {
                    setError(null);
                    setResetting(item);
                  }}
                >
                  {t("home.corrupt.reset")}
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}

      {profiles.length === 0 ? (
        <div className="empty-state">
          <p>{t("home.empty")}</p>
          <button type="button" className="btn btn-primary" onClick={onLearn}>
            <IconPlus size={16} />
            {t("home.empty.learn")}
          </button>
        </div>
      ) : (
        <fieldset className="profile-fieldset">
          <legend className="sr-only">{t("home.targetLegend")}</legend>
          <ul className="profile-list">
            {profiles.map((profile) => {
              const checked = profile.id === selectedId;
              return (
                <li key={profile.id} className={`profile-card${checked ? " is-selected" : ""}`}>
                  <label className="profile-main">
                    <input
                      type="radio"
                      name="detection-target"
                      value={profile.id}
                      checked={checked}
                      onChange={() => onSelect(profile.id)}
                    />
                    {profile.thumbnail ? (
                      <img className="profile-avatar" src={profile.thumbnail} alt="" aria-hidden="true" />
                    ) : (
                      <span className="profile-avatar profile-avatar-text" aria-hidden="true">
                        {profile.name.slice(0, 1)}
                      </span>
                    )}
                    <span className="profile-info">
                      <span className="profile-name">{profile.name}</span>
                      <span className="profile-meta">
                        {t("home.profileMeta", {
                          photos: profile.photo_count,
                          features: profile.feature_count,
                          date: formatDateTime(profile.created_at, lang),
                        })}
                      </span>
                    </span>
                    {checked && <span className="profile-check">{t("home.currentTarget")}</span>}
                  </label>
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm btn-icon"
                    aria-label={t("home.deleteAria", { name: profile.name })}
                    title={t("home.deleteTitle")}
                    onClick={() => {
                      setError(null);
                      setConfirming(profile);
                    }}
                  >
                    <IconTrash size={16} />
                  </button>
                </li>
              );
            })}
          </ul>
        </fieldset>
      )}

      {error && (
        <p className="inline-error" role="alert">
          {error}
        </p>
      )}

      <div className="page-actions page-actions-home">
        <button
          type="button"
          className="btn btn-primary btn-lg"
          disabled={startDisabled}
          onClick={() => void handleStart()}
        >
          <IconPlay size={17} />
          {starting ? t("home.startBusy") : t("home.start")}
        </button>
        {hint && <p className="hint">{hint}</p>}
        {selected && connected && (
          <p className="fine-print">{t("home.selectedFinePrint", { name: selected.name })}</p>
        )}
      </div>

      {resetting && (
        <ConfirmDialog
          title={t("home.resetDialog.title")}
          confirmLabel={t("home.corrupt.reset")}
          cancelLabel={t("common.cancel")}
          danger
          busy={resetBusy}
          onConfirm={() => void handleReset()}
          onCancel={() => setResetting(null)}
        >
          <p>{t("home.resetDialog.body", { id: resetting.id })}</p>
        </ConfirmDialog>
      )}

      {confirming && (
        <ConfirmDialog
          title={t("home.deleteDialog.title")}
          confirmLabel={t("home.deleteTitle")}
          cancelLabel={t("common.cancel")}
          danger
          busy={deleting}
          onConfirm={() => void handleDelete()}
          onCancel={() => setConfirming(null)}
        >
          <p>{t("home.deleteDialog.body1", { name: confirming.name, photos: confirming.photo_count })}</p>
          <p>{t("home.deleteDialog.body2")}</p>
        </ConfirmDialog>
      )}
    </section>
  );
}
