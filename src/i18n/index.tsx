import { createContext, useCallback, useContext, type ReactNode } from "react";
import { en } from "./en";
import { zh, type I18nVars, type MessageKey, type TranslateFn } from "./zh";

export type { I18nVars, MessageKey, TranslateFn } from "./zh";

/** Effective interface language. */
export type Lang = "zh" | "en";
/** Language preference persisted in Settings.language ("system" follows the OS report). */
export type LanguageSetting = "system" | "zh" | "en";

export const DEFAULT_LANG: Lang = "zh";

const dictionaries: Record<Lang, Record<MessageKey, string>> = { zh, en };

/** Locale used for zh-CN / en-US date and time formatting. */
export function localeOf(lang: Lang): string {
  return lang === "en" ? "en-US" : "zh-CN";
}

/** Normalise an untrusted language preference (older backends omit the field -> "system"). */
export function normalizeLanguageSetting(value: unknown): LanguageSetting {
  return value === "zh" || value === "en" || value === "system" ? value : "system";
}

/** Resolve the effective UI language: "system" follows the shell-reported system language. */
export function resolveLang(setting: LanguageSetting | null | undefined, systemLang: Lang): Lang {
  if (setting === "zh" || setting === "en") return setting;
  return systemLang === "en" ? "en" : "zh";
}

/** Translate a message key with {name} interpolation. Unknown keys fall back to the key itself. */
export function translate(lang: Lang, key: MessageKey, vars?: I18nVars): string {
  const dict = dictionaries[lang] ?? zh;
  const template = dict[key] ?? zh[key] ?? key;
  if (!vars) return template;
  return template.replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.prototype.hasOwnProperty.call(vars, name) ? String(vars[name]) : match,
  );
}

/** Build a standalone t() for code outside React render (or the root App before providing context). */
export function makeT(lang: Lang): TranslateFn {
  return (key, vars) => translate(lang, key, vars);
}

export const I18nContext = createContext<Lang>(DEFAULT_LANG);

export function I18nProvider({ lang, children }: { lang: Lang; children: ReactNode }) {
  return <I18nContext.Provider value={lang}>{children}</I18nContext.Provider>;
}

/** Current language + bound translation function for components. */
export function useI18n(): { lang: Lang; t: TranslateFn } {
  const lang = useContext(I18nContext);
  const t = useCallback<TranslateFn>((key, vars) => translate(lang, key, vars), [lang]);
  return { lang, t };
}
