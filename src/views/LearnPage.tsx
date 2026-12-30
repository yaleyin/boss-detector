import { useState } from "react";
import { IconBack, IconCheck, IconPlus, IconTrash, IconWarning } from "../components/Icons";
import { useI18n } from "../i18n";
import { api, errorText } from "../lib/api";
import { MAX_NAME_CHARS, MAX_PHOTOS, photoStatusLabel } from "../lib/labels";
import type { PhotoAnalysis, ProfileSummary } from "../lib/types";

type Props = {
  profiles: ProfileSummary[];
  onSaved: (profile: ProfileSummary) => void;
  onCancel: () => void;
};

const ACCEPTED_EXTENSIONS = "JPG / JPEG / PNG / BMP / WebP";

type Phase = "idle" | "pick" | "save";

export default function LearnPage({ profiles, onSaved, onCancel }: Props) {
  const { t } = useI18n();
  const [items, setItems] = useState<PhotoAnalysis[]>([]);
  const [name, setName] = useState("");
  const [nameError, setNameError] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [info, setInfo] = useState<string | null>(null);
  const [phase, setPhase] = useState<Phase>("idle");
  const usable = items.filter((item) => item.status === "ok");
  const busy = phase !== "idle";
  const remaining = MAX_PHOTOS - items.length;

  const validateName = (raw: string): string | null => {
    const trimmed = raw.trim();
    const len = Array.from(trimmed).length;
    if (len === 0) return t("learn.error.nameEmpty");
    if (len > MAX_NAME_CHARS) return t("learn.error.nameTooLong", { max: MAX_NAME_CHARS });
    if (profiles.some((p) => p.name === trimmed)) return t("learn.error.nameDuplicate");
    return null;
  };

  const handlePick = async () => {
    setError(null);
    setInfo(null);
    if (remaining <= 0) {
      setInfo(t("learn.info.maxPhotos", { max: MAX_PHOTOS }));
      return;
    }
    setPhase("pick");
    try {
      const paths = await api.pickPhotos();
      if (paths.length === 0) return;
      const chosen = paths.slice(0, remaining);
      if (paths.length > remaining) {
        setInfo(t("learn.info.truncated", { max: MAX_PHOTOS, ignored: paths.length - remaining }));
      }
      const results = await api.addPhotos(chosen);
      setItems((prev) => [...prev, ...results]);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setPhase("idle");
    }
  };

  const removeItem = (id: string) => {
    setItems((prev) => prev.filter((item) => item.id !== id));
    setError(null);
  };

  const handleSave = async () => {
    setError(null);
    setInfo(null);
    const problem = validateName(name);
    if (problem) {
      setNameError(problem);
      return;
    }
    if (usable.length === 0) {
      setError(t("learn.error.noPhoto"));
      return;
    }
    setPhase("save");
    try {
      const profile = await api.saveProfile(name.trim(), usable.map((item) => item.id));
      onSaved(profile);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setPhase("idle");
    }
  };

  return (
    <section className="page" aria-labelledby="learn-title">
      <div className="page-head">
        <div>
          <h2 id="learn-title" className="page-title">
            {t("learn.title")}
          </h2>
          <p className="page-lead">{t("learn.lead")}</p>
        </div>
        <button type="button" className="btn btn-ghost" onClick={onCancel} disabled={busy}>
          <IconBack size={16} />
          {t("common.back")}
        </button>
      </div>

      <div className="card">
        <div className="card-head">
          <h3 className="card-title">
            <span className="card-step">1</span>
            {t("learn.step1")}
          </h3>
          <span className="card-count" aria-live="polite">
            {t("learn.selectedCount", { count: items.length, max: MAX_PHOTOS })}
          </span>
        </div>
        <p className="card-hint">{t("learn.formatsHint", { formats: ACCEPTED_EXTENSIONS })}</p>
        <div className="card-actions">
          <button
            type="button"
            className="btn btn-secondary"
            onClick={() => void handlePick()}
            disabled={busy || remaining <= 0}
          >
            <IconPlus size={16} />
            {phase === "pick" ? t("learn.analyzing") : t("learn.pick")}
          </button>
          {usable.length > 0 && (
            <span className="hint hint-inline">{t("learn.usable", { count: usable.length })}</span>
          )}
        </div>
        {info && (
          <p className="notice" role="status">
            {info}
          </p>
        )}
        {items.length > 0 && (
          <ul className="photo-grid">
            {items.map((item) => (
              <li key={item.id} className={`photo-card photo-${item.status}`}>
                <div className="photo-preview">
                  {item.preview_data_url ? (
                    <img src={item.preview_data_url} alt={t("learn.previewAlt", { name: item.file_name })} />
                  ) : (
                    <span className="photo-missing">{t("learn.noPreview")}</span>
                  )}
                </div>
                <div className="photo-body">
                  <div className="photo-title-row">
                    <span className="photo-name" title={item.file_name}>
                      {item.file_name}
                    </span>
                    <span
                      className={`badge ${
                        item.status === "ok"
                          ? "badge-ok"
                          : item.status === "multiple_faces" || item.status === "no_face"
                            ? "badge-warn"
                            : "badge-error"
                      }`}
                    >
                      {photoStatusLabel(item.status, t)}
                    </span>
                  </div>
                  {item.message && <p className="photo-message">{item.message}</p>}
                  {item.status === "ok" && item.crop_data_url && (
                    <div className="crop-row">
                      <img
                        className="crop"
                        src={item.crop_data_url}
                        alt={t("learn.cropAlt", { name: item.file_name })}
                      />
                      <span className="crop-label">{t("learn.cropLabel")}</span>
                    </div>
                  )}
                  {item.quality?.level === "warn" && item.quality.issues.length > 0 && (
                    <ul className="quality-list">
                      {item.quality.issues.map((issue) => (
                        <li key={issue}>
                          <IconWarning size={14} />
                          <span>{issue}</span>
                        </li>
                      ))}
                    </ul>
                  )}
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => removeItem(item.id)}
                    disabled={busy}
                  >
                    <IconTrash size={14} />
                    {t("learn.remove")}
                  </button>
                </div>
              </li>
            ))}
          </ul>
        )}
      </div>

      <div className="card">
        <div className="card-head">
          <h3 className="card-title">
            <span className="card-step">2</span>
            {t("learn.step2")}
          </h3>
        </div>
        <label className="field-label" htmlFor="profile-name">
          {t("learn.nameLabel")}
        </label>
        <input
          id="profile-name"
          className={`text-input${nameError ? " input-invalid" : ""}`}
          type="text"
          value={name}
          placeholder={t("learn.namePlaceholder")}
          autoComplete="off"
          maxLength={MAX_NAME_CHARS + 5}
          aria-invalid={nameError ? true : undefined}
          aria-describedby={nameError ? "profile-name-error" : "profile-name-hint"}
          onChange={(event) => {
            setName(event.target.value);
            if (nameError) setNameError(null);
          }}
          onBlur={() => setNameError(validateName(name))}
          disabled={busy}
        />
        {nameError ? (
          <p id="profile-name-error" className="inline-error" role="alert">
            {nameError}
          </p>
        ) : (
          <p id="profile-name-hint" className="hint">
            {t("learn.nameHint")}
          </p>
        )}
      </div>

      {error && (
        <p className="inline-error" role="alert">
          {error}
        </p>
      )}
      {usable.length === 0 && items.length > 0 && (
        <p className="hint">{t("learn.hint.needOne")}</p>
      )}

      <div className="page-actions">
        <button
          type="button"
          className="btn btn-primary btn-lg"
          onClick={() => void handleSave()}
          disabled={busy || usable.length === 0}
        >
          <IconCheck size={17} />
          {phase === "save" ? t("learn.saving") : t("learn.save")}
        </button>
        <button type="button" className="btn btn-ghost" onClick={onCancel} disabled={busy}>
          {t("common.cancel")}
        </button>
      </div>
    </section>
  );
}
