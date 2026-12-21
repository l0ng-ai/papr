// Resolves an error thrown by a backend command into a localised message.
//
// Supports both structured `{ code, detail }` errors and cr24's standard
// `Error` rejections whose message comes from `AppError`'s `Display` format.

import i18n from "../i18n";

interface CodedError {
  code: string;
  detail?: string | null;
}

const DISPLAY_PREFIXES: ReadonlyArray<readonly [string, string]> = [
  ["database error: ", "db"],
  ["migration error: ", "migration"],
  ["network error: ", "network"],
  ["feed parse error: ", "feedParse"],
  ["OPML error: ", "opml"],
];

function isCoded(e: unknown): e is CodedError {
  return (
    typeof e === "object" &&
    e !== null &&
    typeof (e as { code?: unknown }).code === "string"
  );
}

function translateCode(code: string, detail = ""): string | null {
  const key = `error.${code}`;
  if (!i18n.exists(key)) return null;
  const msg = i18n.t(key, { detail });
  return msg && msg !== key ? msg : null;
}

function resolveMessage(raw: string): string {
  for (const [prefix, code] of DISPLAY_PREFIXES) {
    if (raw.startsWith(prefix)) {
      const detail = raw.slice(prefix.length);
      return translateCode(code, detail) ?? (detail || raw);
    }
  }
  const translated = translateCode(raw);
  if (translated) return translated;
  return raw;
}

/** A user-facing, localised message for any caught error. */
export function errorText(e: unknown): string {
  if (isCoded(e)) {
    const detail = e.detail ?? "";
    const translated = translateCode(e.code, detail);
    if (translated) return translated;
    return detail || i18n.t("error.unknown");
  }
  if (typeof e === "string") return resolveMessage(e);
  if (e instanceof Error) return resolveMessage(e.message);
  if (e && typeof e === "object" && "message" in e) {
    return resolveMessage(String((e as { message: unknown }).message));
  }
  return String(e);
}
