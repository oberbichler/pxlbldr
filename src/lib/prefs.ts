// Sidebar preferences persisted in localStorage (disabled groups, so new groups start enabled).

export interface Prefs {
  photos: boolean;
  videos: boolean;
  disabledSources: string[];
  sidebarOpen: boolean;
}

export const DEFAULT_PREFS: Prefs = { photos: true, videos: true, disabledSources: [], sidebarOpen: true };

const KEY = "pxlbldr.sidebar.v1";

/** Tolerant parse: unknown or malformed fields fall back to the defaults. */
export function parsePrefs(raw: string | null): Prefs {
  let v: unknown;
  try {
    v = raw ? JSON.parse(raw) : null;
  } catch {
    v = null;
  }
  const o = (v && typeof v === "object" ? v : {}) as Record<string, unknown>;
  const bool = (k: keyof Prefs) => (typeof o[k] === "boolean" ? (o[k] as boolean) : (DEFAULT_PREFS[k] as boolean));
  return {
    photos: bool("photos"),
    videos: bool("videos"),
    sidebarOpen: bool("sidebarOpen"),
    disabledSources: Array.isArray(o.disabledSources)
      ? o.disabledSources.filter((s): s is string => typeof s === "string")
      : [],
  };
}

export function loadPrefs(): Prefs {
  try {
    return parsePrefs(localStorage.getItem(KEY));
  } catch {
    return DEFAULT_PREFS;
  }
}

export function savePrefs(p: Prefs): void {
  try {
    localStorage.setItem(KEY, JSON.stringify(p));
  } catch {
    // Storage unavailable: preferences just are not remembered.
  }
}
