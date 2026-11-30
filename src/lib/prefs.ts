// Sidebar preferences persisted in localStorage (disabled groups, so new groups start enabled).

export interface Prefs {
  photos: boolean;
  videos: boolean;
  disabledSources: string[];
  /** Hidden years (`YYYY`); stored as disabled so new years start visible. */
  disabledYears: string[];
  sidebarOpen: boolean;
  /** Sidebar width in px (drag handle). */
  sidebarWidth: number;
}

export const SIDEBAR_MIN = 180;
export const SIDEBAR_MAX = 480;

export const DEFAULT_PREFS: Prefs = {
  photos: true,
  videos: true,
  disabledSources: [],
  disabledYears: [],
  sidebarOpen: true,
  sidebarWidth: 230,
};

export function clampSidebarWidth(w: number): number {
  return Math.min(SIDEBAR_MAX, Math.max(SIDEBAR_MIN, Math.round(w)));
}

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
    sidebarWidth:
      typeof o.sidebarWidth === "number" && Number.isFinite(o.sidebarWidth)
        ? clampSidebarWidth(o.sidebarWidth)
        : DEFAULT_PREFS.sidebarWidth,
    disabledSources: Array.isArray(o.disabledSources)
      ? o.disabledSources.filter((s): s is string => typeof s === "string")
      : [],
    disabledYears: Array.isArray(o.disabledYears)
      ? o.disabledYears.filter((s): s is string => typeof s === "string" && /^\d{4}$/.test(s))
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
