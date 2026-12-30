import { useEffect, useState } from "react";
import { IconBack } from "../components/Icons";
import { useI18n } from "../i18n";
import { errorText } from "../lib/api";
import { sensitivityOptions } from "../lib/labels";
import type { LanguageSetting, Settings, Sensitivity } from "../lib/types";

type Props = {
  settings: Settings;
  onChange: (next: Settings) => Promise<Settings>;
  /** Apply a new language immediately: merges the saved settings, persists, rolls back on failure. */
  onLanguageChange: (next: LanguageSetting) => Promise<void>;
  onBack: () => void;
};

export type TimingKey =
  | "leave_cooldown_secs"
  | "confirm_window_ms"
  | "scan_duration_secs"
  | "active_exit_after_secs"
  | "deep_idle_after_secs"
  | "heartbeat_secs"
  | "popup_auto_close_secs";

type TimingDraft = Record<TimingKey, string>;

export type TimingField = {
  key: TimingKey;
  label: string;
  unit: string;
  min: number;
  max: number;
  defaultValue: number;
  hint: string;
  desc: string;
};

/** Ranges/defaults of the seven time settings; labels/units/explanations come from i18n. */
export const TIMING_SPECS: { key: TimingKey; min: number; max: number; defaultValue: number }[] = [
  { key: "leave_cooldown_secs", min: 5, max: 300, defaultValue: 30 },
  { key: "confirm_window_ms", min: 300, max: 3000, defaultValue: 1000 },
  { key: "scan_duration_secs", min: 1, max: 30, defaultValue: 5 },
  { key: "active_exit_after_secs", min: 1, max: 60, defaultValue: 3 },
  { key: "deep_idle_after_secs", min: 30, max: 3600, defaultValue: 300 },
  { key: "heartbeat_secs", min: 5, max: 180, defaultValue: 45 },
  { key: "popup_auto_close_secs", min: 3, max: 60, defaultValue: 10 },
];

export const DEEP_IDLE_MIN_GAP_SECS = 5;

/** The seven time settings with localized labels/units/explanations for the active language. */
export function timingFields(t: ReturnType<typeof useI18n>["t"]): TimingField[] {
  return TIMING_SPECS.map((spec) => ({
    ...spec,
    label: t(`timing.${spec.key}.label`),
    unit: t(`timing.${spec.key}.unit`),
    hint: t(`timing.${spec.key}.hint`),
    desc: t(`timing.${spec.key}.desc`),
  }));
}

function toDraft(settings: Settings): TimingDraft {
  const draft = {} as TimingDraft;
  for (const spec of TIMING_SPECS) {
    draft[spec.key] = String(settings[spec.key]);
  }
  return draft;
}

/** Only the seven timing values; used to avoid resetting the draft when unrelated settings change. */
function timingSignature(settings: Settings): string {
  return TIMING_SPECS.map((spec) => String(settings[spec.key])).join(",");
}

export type TimingValidation =
  | { ok: true; values: Record<TimingKey, number> }
  | { ok: false; error: string };

/** Client-side mirror of the shell validation: integer ranges plus deep_idle >= active_exit + 5. */
export function validateTimingDraft(
  draft: TimingDraft,
  t: ReturnType<typeof useI18n>["t"],
): TimingValidation {
  const values = {} as Record<TimingKey, number>;
  for (const spec of TIMING_SPECS) {
    const label = t(`timing.${spec.key}.label`);
    const unit = t(`timing.${spec.key}.unit`);
    const raw = draft[spec.key].trim();
    if (!/^\d+$/.test(raw)) {
      return { ok: false, error: t("timing.error.integer", { label, min: spec.min, max: spec.max, unit }) };
    }
    const value = Number(raw);
    if (value < spec.min || value > spec.max) {
      return {
        ok: false,
        error: t("timing.error.range", { label, min: spec.min, max: spec.max, unit, value }),
      };
    }
    values[spec.key] = value;
  }
  const minDeep = values.active_exit_after_secs + DEEP_IDLE_MIN_GAP_SECS;
  if (values.deep_idle_after_secs < minDeep) {
    return {
      ok: false,
      error: t("timing.error.deepIdle", {
        gap: DEEP_IDLE_MIN_GAP_SECS,
        deep: values.deep_idle_after_secs,
        min: minDeep,
      }),
    };
  }
  return { ok: true, values };
}

export default function SettingsPage({ settings, onChange, onLanguageChange, onBack }: Props) {
  const { t } = useI18n();
  const fields = timingFields(t);
  const options = sensitivityOptions(t);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [languageError, setLanguageError] = useState<string | null>(null);
  const [draft, setDraft] = useState<TimingDraft>(() => toDraft(settings));
  const [timingError, setTimingError] = useState<string | null>(null);
  const [timingNotice, setTimingNotice] = useState<string | null>(null);

  // Keep the draft in sync with the saved timing values (boot, save from another control), but
  // never discard an unsaved draft just because unrelated settings (e.g. the language) changed.
  const savedTiming = timingSignature(settings);
  useEffect(() => {
    setDraft(toDraft(settings));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [savedTiming]);

  const apply = async (key: string, next: Settings) => {
    setBusy(key);
    setError(null);
    try {
      await onChange(next);
    } catch (err) {
      setError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  const changeLanguage = async (next: LanguageSetting) => {
    if (next === (settings.language ?? "system")) return;
    setBusy("language");
    setLanguageError(null);
    // Clear notices/errors that were rendered in the previous language.
    setError(null);
    setTimingError(null);
    setTimingNotice(null);
    try {
      await onLanguageChange(next);
    } catch {
      // The select is controlled by the saved settings, so a failed save rolls the choice back.
      setLanguageError(t("settings.language.saveFailed"));
    } finally {
      setBusy(null);
    }
  };

  const editTiming = (key: TimingKey, value: string) => {
    setDraft((prev) => ({ ...prev, [key]: value }));
    setTimingError(null);
    setTimingNotice(null);
  };

  const saveTiming = async () => {
    setTimingError(null);
    setTimingNotice(null);
    const result = validateTimingDraft(draft, t);
    if (!result.ok) {
      setTimingError(result.error);
      return;
    }
    setBusy("timing");
    setError(null);
    try {
      const saved = await onChange({ ...settings, ...result.values });
      setDraft(toDraft(saved));
      setTimingNotice(t("settings.timing.saved"));
    } catch (err) {
      setTimingError(errorText(err));
    } finally {
      setBusy(null);
    }
  };

  const resetTimingDraft = () => {
    setDraft(toDraft(settings));
    setTimingError(null);
    setTimingNotice(null);
  };

  return (
    <section className="page" aria-labelledby="settings-title">
      <div className="page-head">
        <div>
          <h2 id="settings-title" className="page-title">
            {t("settings.title")}
          </h2>
          <p className="page-lead">{t("settings.lead")}</p>
        </div>
        <button type="button" className="btn btn-ghost" onClick={onBack}>
          <IconBack size={16} />
          {t("common.back")}
        </button>
      </div>

      {error && (
        <p className="inline-error" role="alert">
          {error}
        </p>
      )}

      {/* Interface language: applied immediately by the shell. */}
      <div className="card settings-card">
        <div className="setting-row">
          <div className="setting-text">
            <label className="setting-label" htmlFor="setting-language">
              {t("settings.language.legend")}
            </label>
            <p className="setting-desc" id="setting-language-desc">
              {t("settings.language.desc")}
            </p>
          </div>
          <select
            id="setting-language"
            className="setting-select"
            value={settings.language ?? "system"}
            aria-describedby="setting-language-desc"
            disabled={busy !== null}
            onChange={(event) => void changeLanguage(event.target.value as LanguageSetting)}
          >
            <option value="system">{t("settings.language.system")}</option>
            <option value="zh">{t("settings.language.zh")}</option>
            <option value="en">{t("settings.language.en")}</option>
          </select>
        </div>
        {languageError && (
          <p className="inline-error" role="alert">
            {languageError}
          </p>
        )}
      </div>

      <div className="card settings-card">
        <div className="setting-row">
          <div className="setting-text">
            <label className="setting-label" htmlFor="setting-sound">
              {t("settings.sound.label")}
            </label>
            <p className="setting-desc" id="setting-sound-desc">
              {t("settings.sound.desc")}
            </p>
          </div>
          <input
            id="setting-sound"
            className="switch"
            type="checkbox"
            role="switch"
            checked={settings.sound}
            aria-describedby="setting-sound-desc"
            disabled={busy !== null}
            onChange={(event) => void apply("sound", { ...settings, sound: event.target.checked })}
          />
        </div>
      </div>

      <div className="card settings-card">
        <fieldset className="setting-fieldset">
          <legend className="setting-label">{t("settings.sensitivity.legend")}</legend>
          <p className="setting-desc" id="setting-sensitivity-desc">
            {t("settings.sensitivity.desc")}
          </p>
          <div className="radio-list" role="radiogroup" aria-describedby="setting-sensitivity-desc">
            {options.map((option) => {
              const id = `sensitivity-${option.value}`;
              return (
                <label key={option.value} className={`radio-card${settings.sensitivity === option.value ? " is-selected" : ""}`}>
                  <input
                    type="radio"
                    name="sensitivity"
                    id={id}
                    value={option.value}
                    checked={settings.sensitivity === option.value}
                    disabled={busy !== null}
                    onChange={() =>
                      void apply(
                        "sensitivity",
                        { ...settings, sensitivity: option.value as Sensitivity },
                      )
                    }
                  />
                  <span className="radio-text">
                    <span className="radio-label">
                      {option.label}
                      {option.value === "balanced" && <span className="tag">{t("sensitivity.defaultTag")}</span>}
                    </span>
                    <span className="radio-desc">{option.description}</span>
                  </span>
                </label>
              );
            })}
          </div>
        </fieldset>
      </div>

      <div className="card settings-card">
        <fieldset className="setting-fieldset">
          <legend className="setting-label">{t("settings.timing.legend")}</legend>
          <p className="setting-desc">{t("settings.timing.desc")}</p>
          {timingError && (
            <p className="inline-error timing-inline" role="alert">
              {timingError}
            </p>
          )}
          {timingNotice && !timingError && (
            <p className="timing-success" role="status">
              {timingNotice}
            </p>
          )}
          <div className="timing-grid">
            {fields.map((field) => {
              const id = `timing-${field.key}`;
              const descId = `${id}-desc`;
              return (
                <div className="timing-field" key={field.key}>
                  <label className="setting-label" htmlFor={id}>
                    {t("timing.fieldLabel", { label: field.label, unit: field.unit })}
                  </label>
                  <input
                    id={id}
                    className="timing-input"
                    type="number"
                    inputMode="numeric"
                    min={field.min}
                    max={field.max}
                    step={1}
                    value={draft[field.key]}
                    aria-describedby={descId}
                    disabled={busy !== null}
                    onChange={(event) => editTiming(field.key, event.target.value)}
                  />
                  <p className="setting-desc timing-desc" id={descId}>
                    {t("timing.detail", { hint: field.hint, desc: field.desc })}
                  </p>
                </div>
              );
            })}
          </div>
          <div className="timing-actions">
            <button
              type="button"
              className="btn btn-primary"
              onClick={() => void saveTiming()}
              disabled={busy !== null}
            >
              {busy === "timing" ? t("settings.timing.saveBusy") : t("settings.timing.save")}
            </button>
            <button
              type="button"
              className="btn btn-ghost"
              onClick={resetTimingDraft}
              disabled={busy !== null}
            >
              {t("settings.timing.reset")}
            </button>
          </div>
        </fieldset>
      </div>

      <div className="card settings-card">
        <div className="setting-row">
          <div className="setting-text">
            <label className="setting-label" htmlFor="setting-autostart">
              {t("settings.autostart.label")}
            </label>
            <p className="setting-desc" id="setting-autostart-desc">
              {t("settings.autostart.desc")}
            </p>
          </div>
          <input
            id="setting-autostart"
            className="switch"
            type="checkbox"
            role="switch"
            checked={settings.autostart}
            aria-describedby="setting-autostart-desc"
            disabled={busy !== null}
            onChange={(event) =>
              void apply("autostart", { ...settings, autostart: event.target.checked })
            }
          />
        </div>
      </div>
    </section>
  );
}
