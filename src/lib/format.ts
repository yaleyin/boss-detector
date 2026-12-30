import type { Lang } from "../i18n";
import { localeOf } from "../i18n";

// Locale-aware display helpers for backend values: user data is shown as-is, but dates and
// clock times are formatted for the active language (zh-CN / en-US). Unparseable input passes through.

/** Format a backend "YYYY-MM-DD HH:MM[:SS]" timestamp in the active locale. */
export function formatDateTime(value: string, lang: Lang): string {
  const m = /^(\d{4})-(\d{2})-(\d{2})(?:[ T](\d{2}):(\d{2})(?::(\d{2}))?)?$/.exec(value.trim());
  if (!m) return value;
  const date = new Date(
    Number(m[1]),
    Number(m[2]) - 1,
    Number(m[3]),
    Number(m[4] ?? "0"),
    Number(m[5] ?? "0"),
    Number(m[6] ?? "0"),
  );
  if (Number.isNaN(date.getTime())) return value;
  try {
    return date.toLocaleString(localeOf(lang), {
      year: "numeric",
      month: "2-digit",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      hour12: false,
    });
  } catch {
    return value;
  }
}

/** Format a backend "HH:MM:SS" clock time in the active locale (zh-CN 24h, en-US 12h). */
export function formatClockTime(value: string, lang: Lang): string {
  const m = /^(\d{1,2}):(\d{2})(?::(\d{2}))?$/.exec(value.trim());
  if (!m) return value;
  const date = new Date(2000, 0, 1, Number(m[1]), Number(m[2]), Number(m[3] ?? "0"));
  if (Number.isNaN(date.getTime())) return value;
  try {
    return date.toLocaleTimeString(localeOf(lang), {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
      hour12: lang === "en",
    });
  } catch {
    return value;
  }
}
