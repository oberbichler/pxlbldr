import type { Entry } from "../types";
import { sourceGroup } from "./sources";

export type Row =
  | { kind: "month"; month: string; label: string }
  | { kind: "day"; day: string; label: string; entryIds: number[] }
  | { kind: "tiles"; day: string; entryIds: number[] };

const monthFmt = new Intl.DateTimeFormat("de-DE", { month: "long", year: "numeric" });
const dayFmt = new Intl.DateTimeFormat("de-DE", { weekday: "short", day: "numeric", month: "short" });

/** Parse `YYYY-MM-DD` as a local date (not UTC). */
function parseDay(day: string): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d);
}

/** Entries must be pre-sorted (newest first); consecutive same-day entries are grouped. */
export function buildRows(entries: Entry[], perRow: number): Row[] {
  const size = Math.max(1, Math.floor(perRow));
  const rows: Row[] = [];
  let i = 0;
  let lastMonth = "";
  while (i < entries.length) {
    const day = entries[i].day;
    const ids: number[] = [];
    while (i < entries.length && entries[i].day === day) ids.push(entries[i++].id);
    const date = parseDay(day);
    const month = day.slice(0, 7);
    if (month !== lastMonth) {
      rows.push({ kind: "month", month, label: monthFmt.format(date) });
      lastMonth = month;
    }
    rows.push({ kind: "day", day, label: dayFmt.format(date), entryIds: ids });
    for (let j = 0; j < ids.length; j += size) {
      rows.push({ kind: "tiles", day, entryIds: ids.slice(j, j + size) });
    }
  }
  return rows;
}

export interface MediaFilter {
  photos: boolean;
  videos: boolean;
  /** Source group names (see `sourceGroup`) whose entries are hidden. */
  disabledSources: ReadonlySet<string>;
  /** Years (`YYYY`) whose entries are hidden. */
  disabledYears: ReadonlySet<string>;
}

/** Year of an entry (local capture day), `YYYY`. */
export const entryYear = (e: Entry): string => e.day.slice(0, 4);

/** Entries visible under the sidebar toggles (screenshots count as photos). */
export function filterEntries(entries: Entry[], f: MediaFilter): Entry[] {
  return entries.filter(
    (e) =>
      (e.kind === "video" ? f.videos : f.photos) &&
      !f.disabledSources.has(sourceGroup(e.relDir)) &&
      !f.disabledYears.has(entryYear(e)),
  );
}
