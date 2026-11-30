import type { Entry } from "../types";
import { sourceGroup } from "./sources";

export type Row =
  | { kind: "year"; year: string; entryIds: number[] }
  | { kind: "month"; month: string; label: string; entryIds: number[] }
  | { kind: "day"; day: string; label: string; entryIds: number[] }
  /** One justified row: all tiles share `height`; `widths` per tile (px). */
  | { kind: "tiles"; day: string; entryIds: number[]; height: number; widths: number[] };

const monthFmt = new Intl.DateTimeFormat("de-DE", { month: "long", year: "numeric" });
const dayFmt = new Intl.DateTimeFormat("de-DE", { weekday: "short", day: "numeric", month: "short" });

/** Parse `YYYY-MM-DD` as a local date (not UTC). */
function parseDay(day: string): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d);
}

/** Display aspect ratio (width / height) of an entry; rotation 90/270 swaps the sides. Extreme
 * panoramas are clamped so a tile never becomes a sliver; unknown sizes count as square. */
export function aspect(e: Entry): number {
  let w = e.width;
  let h = e.height;
  if (e.orientation === 90 || e.orientation === 270) [w, h] = [h, w];
  if (!(w > 0 && h > 0)) return 1;
  return Math.min(3, Math.max(0.4, w / h));
}

export interface JustifiedRow {
  start: number;
  count: number;
  height: number;
  widths: number[];
}

/** Google-Photos-style justified layout: fills each row to exactly `width` by scaling its height
 * around `target`; the last row keeps `target` (not stretched). Widths are whole pixels and a
 * full row's widths plus gaps add up to `width`. */
export function justify(ratios: number[], width: number, target: number, gap: number): JustifiedRow[] {
  const rows: JustifiedRow[] = [];
  const w = Math.max(1, width);
  let start = 0;
  while (start < ratios.length) {
    let sum = 0;
    let count = 0;
    while (start + count < ratios.length) {
      sum += ratios[start + count];
      count++;
      if (sum * target + gap * (count - 1) >= w) break;
    }
    const full = sum * target + gap * (count - 1) >= w;
    const height = full ? (w - gap * (count - 1)) / sum : target;
    const widths = ratios.slice(start, start + count).map((r) => Math.max(1, Math.floor(r * height)));
    if (full) widths[count - 1] += w - gap * (count - 1) - widths.reduce((a, b) => a + b, 0);
    rows.push({ start, count, height: Math.round(height), widths });
    start += count;
  }
  return rows;
}

/** Entries must be pre-sorted (newest first); consecutive same-day entries are grouped and laid
 * out as justified rows of `width` px around the row height `target`. */
export function buildRows(entries: Entry[], width: number, target: number, gap: number): Row[] {
  const rows: Row[] = [];
  let i = 0;
  let yearRow = null as Extract<Row, { kind: "year" }> | null;
  let monthRow = null as Extract<Row, { kind: "month" }> | null;
  while (i < entries.length) {
    const day = entries[i].day;
    const group: Entry[] = [];
    while (i < entries.length && entries[i].day === day) group.push(entries[i++]);
    const ids = group.map((e) => e.id);
    const date = parseDay(day);
    const month = day.slice(0, 7);
    const year = day.slice(0, 4);
    if (yearRow === null || yearRow.year !== year) {
      yearRow = { kind: "year", year, entryIds: [] };
      rows.push(yearRow);
    }
    if (monthRow === null || monthRow.month !== month) {
      monthRow = { kind: "month", month, label: monthFmt.format(date), entryIds: [] };
      rows.push(monthRow);
    }
    yearRow.entryIds.push(...ids);
    monthRow.entryIds.push(...ids);
    rows.push({ kind: "day", day, label: dayFmt.format(date), entryIds: ids });
    for (const r of justify(group.map(aspect), width, target, gap)) {
      rows.push({ kind: "tiles", day, entryIds: ids.slice(r.start, r.start + r.count), height: r.height, widths: r.widths });
    }
  }
  return rows;
}

export interface MediaFilter {
  /** `all`, or only photos (screenshots count as photos) or only videos. */
  media: "all" | "photos" | "videos";
  /** Source group names (see `sourceGroup`) whose entries are hidden. */
  disabledSources: ReadonlySet<string>;
  /** Only this year (`YYYY`), or `null` for all years. */
  year: string | null;
}

/** Year of an entry (local capture day), `YYYY`. */
export const entryYear = (e: Entry): string => e.day.slice(0, 4);

export function mediaMatches(e: Entry, media: MediaFilter["media"]): boolean {
  return media === "all" || (media === "videos") === (e.kind === "video");
}

/** Entries visible under the sidebar toggles (screenshots count as photos). */
export function filterEntries(entries: Entry[], f: MediaFilter): Entry[] {
  return entries.filter(
    (e) =>
      mediaMatches(e, f.media) &&
      !f.disabledSources.has(sourceGroup(e.relDir)) &&
      (f.year === null || entryYear(e) === f.year),
  );
}
