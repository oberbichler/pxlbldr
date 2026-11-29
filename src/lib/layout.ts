import type { Entry } from "../types";

export type Row =
  | { kind: "month"; label: string }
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
      rows.push({ kind: "month", label: monthFmt.format(date) });
      lastMonth = month;
    }
    rows.push({ kind: "day", day, label: dayFmt.format(date), entryIds: ids });
    for (let j = 0; j < ids.length; j += size) {
      rows.push({ kind: "tiles", day, entryIds: ids.slice(j, j + size) });
    }
  }
  return rows;
}

export type KindFilter = "all" | "photo" | "video" | "screenshot";
export type SourceFilter = "all" | "camera" | "whatsapp" | "screenshots" | "other";

function sourceOf(relDir: string): Exclude<SourceFilter, "all"> {
  if (relDir.startsWith("DCIM/")) return "camera";
  if (relDir.includes("WhatsApp")) return "whatsapp";
  if (relDir.includes("Screenshots")) return "screenshots";
  return "other";
}

export function filterEntries(entries: Entry[], filter: KindFilter, source: SourceFilter): Entry[] {
  return entries.filter(
    (e) => (filter === "all" || e.kind === filter) && (source === "all" || sourceOf(e.relDir) === source),
  );
}
