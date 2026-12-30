import { useCallback, useEffect, useMemo, useState } from "react";
import { IconWarning, Logo } from "./components/Icons";
import {
  I18nProvider,
  makeT,
  normalizeLanguageSetting,
  resolveLang,
  type Lang,
} from "./i18n";
import { api, errorText } from "./lib/api";
import { formatClockTime } from "./lib/format";
import type {
  AlertInfo,
  AppInfo,
  CameraStatus,
  CorruptProfileInfo,
  EngineStatus,
  LanguageSetting,
  ProfileSummary,
  Settings,
} from "./lib/types";
import CameraPage from "./views/CameraPage";
import DetectionPage from "./views/DetectionPage";
import HomePage from "./views/HomePage";
import LearnPage from "./views/LearnPage";
import SettingsPage from "./views/SettingsPage";

type View = "camera" | "learn" | "home" | "detection" | "settings";

const DEFAULT_SETTINGS: Settings = {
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
const DEFAULT_CAMERA: CameraStatus = { state: "no_camera" };

/** Fill defaults and normalise the language preference (older shells omit `language` -> "system"). */
function normalizeSettings(raw: Partial<Settings> | null | undefined): Settings {
  const merged = { ...DEFAULT_SETTINGS, ...(raw ?? {}) };
  return { ...merged, language: normalizeLanguageSetting(merged.language) };
}

export default function App() {
  const [loading, setLoading] = useState(true);
  const [fatal, setFatal] = useState<string | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  const [info, setInfo] = useState<AppInfo | null>(null);
  const [camera, setCamera] = useState<CameraStatus>(DEFAULT_CAMERA);
  const [engine, setEngine] = useState<EngineStatus>({ state: "stopped" });
  const [profiles, setProfiles] = useState<ProfileSummary[]>([]);
  const [settings, setSettings] = useState<Settings>(DEFAULT_SETTINGS);
  const [systemLang, setSystemLang] = useState<Lang>("zh");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [corrupt, setCorrupt] = useState<CorruptProfileInfo[]>([]);

  const [view, setView] = useState<View>("home");
  const [settingsBack, setSettingsBack] = useState<"home" | "detection">("home");
  const [notice, setNotice] = useState<string | null>(null);
  const [alert, setAlert] = useState<AlertInfo | null>(null);
  const [engineError, setEngineError] = useState<string | null>(null);

  // Effective UI language: explicit setting, or the OS language reported by the shell.
  const lang = resolveLang(settings.language ?? "system", systemLang);
  const t = useMemo(() => makeT(lang), [lang]);

  // Keep the document language and title in sync with the active language.
  useEffect(() => {
    document.documentElement.lang = lang === "en" ? "en" : "zh-CN";
    document.title = t("app.documentTitle");
  }, [lang, t]);

  // Initial load: camera status, engine status, profiles, settings, system language, backend info.
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setFatal(null);
    (async () => {
      try {
        const [
          appInfo,
          cameraStatus,
          engineStatus,
          profileList,
          loadedSettings,
          corruptList,
          engineErrorState,
          systemLanguage,
        ] = await Promise.all([
          api.getAppInfo(),
          api.getCameraStatus(),
          api.getEngineStatus(),
          api.listProfiles(),
          api.getSettings(),
          api.getCorruptProfiles(),
          api.getEngineError(),
          api.getSystemLanguage(),
        ]);
        if (cancelled) return;
        setInfo(appInfo);
        setCamera(cameraStatus);
        setEngine(engineStatus);
        setProfiles(profileList);
        // Older shells omit `language`: treated as "system" (follows the OS language).
        setSettings(normalizeSettings(loadedSettings));
        setSystemLang(systemLanguage);
        setCorrupt(corruptList);
        setEngineError(engineErrorState);
        setSelectedId(profileList[0]?.id ?? null);
        // Detection in progress (window reopened from tray) -> panel.
        // No profiles (or a detection session from autostart) -> first-run camera step.
        setView(
          engineStatus.state !== "stopped" ? "detection" : profileList.length === 0 ? "camera" : "home",
        );
        setLoading(false);
      } catch (err) {
        if (!cancelled) {
          setFatal(errorText(err));
          setLoading(false);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [reloadKey]);

  const onEngineEvent = useCallback((next: EngineStatus) => {
    setEngine(next);
    // A new monitoring session clears any previous fatal engine error (mirrors the shell state).
    if (next.state === "monitoring") setEngineError(null);
    setView((current) => {
      if (next.state === "stopped") return current === "detection" ? "home" : current;
      // Detection started / restored while the window is on a non-detection page.
      if (current === "home" || current === "camera" || current === "learn") return "detection";
      return current;
    });
  }, []);

  // Backend events -> state. Events are emitted by the shell for every backend transition.
  useEffect(() => {
    let alive = true;
    const unlisteners: Array<() => void> = [];
    const keep = (subscription: Promise<() => void>) => {
      void subscription
        .then((unlisten) => {
          if (alive) unlisteners.push(unlisten);
          else unlisten();
        })
        .catch(() => {
          /* event bridge unavailable (e.g. browser preview); polling-free UI still works */
        });
    };
    keep(api.onCameraStatus((next) => setCamera(next)));
    keep(api.onEngineStatus(onEngineEvent));
    keep(api.onAlert((next) => setAlert(next)));
    keep(api.onEngineError((message) => setEngineError(message)));
    return () => {
      alive = false;
      for (const unlisten of unlisteners) unlisten();
    };
  }, [onEngineEvent]);

  useEffect(() => {
    if (!alert) return;
    const timer = window.setTimeout(() => setAlert(null), 8000);
    return () => window.clearTimeout(timer);
  }, [alert]);

  useEffect(() => {
    if (!notice) return;
    const timer = window.setTimeout(() => setNotice(null), 6000);
    return () => window.clearTimeout(timer);
  }, [notice]);

  const refreshCamera = useCallback(async () => {
    const next = await api.refreshCamera();
    setCamera(next);
  }, []);

  const openPrivacy = useCallback(async () => {
    await api.openCameraPrivacySettings();
  }, []);

  const handleDelete = async (id: string) => {
    await api.deleteProfile(id);
    const next = profiles.filter((p) => p.id !== id);
    setProfiles(next);
    if (selectedId === id) setSelectedId(next[0]?.id ?? null);
    if (next.length === 0) setView("camera");
    setNotice(t("notice.profileDeleted"));
  };

  const handleResetCorrupt = async (id: string) => {
    await api.deleteProfile(id);
    setCorrupt((prev) => prev.filter((c) => c.id !== id));
    setNotice(t("notice.corruptReset"));
  };

  const handleStart = async (profileId: string) => {
    const status = await api.startDetection(profileId);
    setEngineError(null);
    onEngineEvent(status);
  };

  const handlePause = async () => {
    const status = await api.pauseDetection();
    onEngineEvent(status);
  };

  const handleResume = async () => {
    const status = await api.resumeDetection();
    onEngineEvent(status);
  };

  const handleStop = async () => {
    const status = await api.stopDetection();
    if (engineError) {
      // An explicit stop clears the recorded fatal engine error in the shell too.
      try {
        await api.clearEngineError();
      } catch {
        /* the local banner is still dismissed */
      }
      setEngineError(null);
    }
    onEngineEvent(status);
  };

  const dismissEngineError = async () => {
    setEngineError(null);
    try {
      await api.clearEngineError();
    } catch {
      /* the banner is dismissed locally even if the shell call fails */
    }
  };

  const handleSaved = (profile: ProfileSummary) => {
    setProfiles((prev) => [...prev, profile]);
    setSelectedId(profile.id);
    setView("home");
    setNotice(t("notice.profileSaved", { name: profile.name }));
  };

  const handleSettingsChange = async (next: Settings): Promise<Settings> => {
    const saved = normalizeSettings(await api.updateSettings(normalizeSettings(next)));
    setSettings(saved);
    return saved;
  };

  // Language switch: merge the language into the *saved* settings (never the timing form
  // draft), persist, then refresh backend-backed state so no stale-language copy remains.
  const handleLanguageChange = async (next: LanguageSetting): Promise<void> => {
    const saved = normalizeSettings(
      await api.updateSettings(normalizeSettings({ ...settings, language: next })),
    );
    setSettings(saved);
    setNotice(null);
    try {
      const [cameraStatus, engineStatus, profileList, corruptList, engineErrorState] = await Promise.all([
        api.getCameraStatus(),
        api.getEngineStatus(),
        api.listProfiles(),
        api.getCorruptProfiles(),
        api.getEngineError(),
      ]);
      setCamera(cameraStatus);
      setEngine(engineStatus);
      setProfiles(profileList);
      setCorrupt(corruptList);
      setEngineError(engineErrorState);
      setSelectedId((prev) =>
        prev && profileList.some((p) => p.id === prev) ? prev : (profileList[0]?.id ?? null),
      );
    } catch {
      /* the language itself is saved; keep the current state if a refresh call fails */
    }
  };

  const openSettings = (from: "home" | "detection") => {
    setSettingsBack(from);
    setView("settings");
  };

  const backFromSettings = () => {
    if (engine.state === "stopped" && profiles.length === 0) {
      setView("camera");
    } else if (settingsBack === "detection" && engine.state !== "stopped") {
      setView("detection");
    } else {
      setView("home");
    }
  };

  const cancelLearn = () => {
    setView(profiles.length === 0 ? "camera" : "home");
  };

  let content: React.ReactNode;
  if (loading) {
    content = (
      <section className="page" aria-live="polite">
        <p className="loading">{t("app.loading")}</p>
      </section>
    );
  } else if (fatal) {
    content = (
      <section className="page" aria-labelledby="fatal-title">
        <h2 id="fatal-title" className="page-title">
          {t("app.fatalTitle")}
        </h2>
        <p className="inline-error" role="alert">
          {fatal}
        </p>
        <div className="page-actions">
          <button type="button" className="btn btn-primary" onClick={() => setReloadKey((k) => k + 1)}>
            {t("app.retry")}
          </button>
        </div>
      </section>
    );
  } else if (view === "camera") {
    content = (
      <CameraPage
        camera={camera}
        hasProfiles={profiles.length > 0}
        onRefresh={refreshCamera}
        onOpenPrivacy={openPrivacy}
        onNext={() => setView(profiles.length === 0 ? "learn" : "home")}
      />
    );
  } else if (view === "learn") {
    content = <LearnPage profiles={profiles} onSaved={handleSaved} onCancel={cancelLearn} />;
  } else if (view === "detection") {
    content = (
      <DetectionPage
        engine={engine}
        camera={camera}
        onOpenPrivacy={openPrivacy}
        onPause={handlePause}
        onResume={handleResume}
        onStop={handleStop}
        onSettings={() => openSettings("detection")}
        onBackHome={() => setView("home")}
      />
    );
  } else if (view === "settings") {
    content = (
      <SettingsPage
        settings={settings}
        onChange={handleSettingsChange}
        onLanguageChange={handleLanguageChange}
        onBack={backFromSettings}
      />
    );
  } else {
    content = (
      <HomePage
        camera={camera}
        profiles={profiles}
        selectedId={selectedId}
        engine={engine}
        notice={notice}
        onSelect={setSelectedId}
        onDelete={handleDelete}
        onStart={handleStart}
        onLearn={() => setView("learn")}
        onSettings={() => openSettings("home")}
        onRefreshCamera={refreshCamera}
        onOpenPrivacy={openPrivacy}
        corrupt={corrupt}
        onResetCorrupt={handleResetCorrupt}
      />
    );
  }

  return (
    <I18nProvider lang={lang}>
      <div className="app">
        <header className="app-header">
          <div className="brand">
            <Logo size={38} />
            <div className="brand-text">
              <h1>Boss Detector</h1>
              <p>{t("app.tagline")}</p>
            </div>
          </div>
        </header>

        {engineError && !loading && !fatal && (
          <div className="engine-error-banner" role="alert">
            <IconWarning size={18} />
            <div className="engine-error-text">
              <strong>{t("app.engineStopped")}</strong>
              <span>{engineError}</span>
            </div>
            <button
              type="button"
              className="btn btn-secondary btn-sm"
              onClick={() => void dismissEngineError()}
            >
              {t("app.gotIt")}
            </button>
          </div>
        )}

        <main className="app-main">{content}</main>

        <footer className="app-footer">
          <span>{t("app.footer")}</span>
          {info && <span className="footer-meta">v{info.version}</span>}
        </footer>

        {alert && (
          <div className="alert-toast" role="status" aria-live="polite">
            <span className="alert-toast-dot" aria-hidden="true" />
            <span>
              {t("app.alertFound")}
              <strong>{alert.profile_name}</strong>
            </span>
            <span className="alert-toast-time">{formatClockTime(alert.time, lang)}</span>
          </div>
        )}
      </div>
    </I18nProvider>
  );
}
