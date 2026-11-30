// Sidebar preferences persisted in localStorage.

/** Media type filter: everything, or only photos (incl. screenshots) or only videos. */
export type MediaChoice = "all" | "photos" | "videos";

export interface Prefs {
  media: MediaChoice;
  /** Hidden sources; stored as disabled so new sources start visible. */
  disabledSources: string[];
  /** One year (`YYYY`) or `null` for all years. */
  year: string | null;
  sidebarOpen: boolean;
  /** Sidebar width in px (drag handle). */
  sidebarWidth: number;
}

export const SIDEBAR_MIN = 180;
export const SIDEBAR_MAX = 480;

export const DEFAULT_PREFS: Prefs = {
  media: "all",
  disabledSources: [],
  year: null,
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
  // Before 0.6 photos and videos were two independent switches.
  const legacy = (): MediaChoice =>
    o.photos === false && o.videos !== false ? "videos" : o.videos === false && o.photos !== false ? "photos" : "all";
  return {
    media: o.media === "all" || o.media === "photos" || o.media === "videos" ? o.media : legacy(),
    year: typeof o.year === "string" && /^\d{4}$/.test(o.year) ? o.year : null,
    sidebarOpen: bool("sidebarOpen"),
    sidebarWidth:
      typeof o.sidebarWidth === "number" && Number.isFinite(o.sidebarWidth)
        ? clampSidebarWidth(o.sidebarWidth)
        : DEFAULT_PREFS.sidebarWidth,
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
