// Source groups (where on the phone an entry lives) for the sidebar.
import type { Entry } from "../types";
import { entryYear, mediaMatches, type MediaFilter } from "./layout";

/** Friendly German group name for a MediaStore `relative_path`; also the group's stable key. */
export function sourceGroup(relDir: string): string {
  const dir = relDir.replace(/\/+$/, "");
  if (dir.includes("Screenshots")) return "Screenshots";
  if (dir === "DCIM/Camera") return "Kamera";
  if (dir === "DCIM/PhotosEditor") return "Bearbeitet";
  if (dir.endsWith("WhatsApp Images")) return "WhatsApp Bilder";
  if (dir.endsWith("WhatsApp Video")) return "WhatsApp Videos";
  if (dir.endsWith("WhatsApp Animated Gifs")) return "WhatsApp GIFs";
  if (dir === "Pictures/WhatsApp") return "WhatsApp (gespeichert)";
  if (dir === "Download" || dir.startsWith("Download/")) return "Downloads";
  if (dir === "Movies") return "Filme";
  if (dir === "Pictures") return "Bilder";
  const last = dir.slice(dir.lastIndexOf("/") + 1);
  return last || "Speicher";
}

export interface SourceCount {
  name: string;
  count: number;
}

/** One row per group, by count descending (ties by name). */
export function sourceCounts(entries: Entry[]): SourceCount[] {
  const counts = new Map<string, number>();
  for (const e of entries) {
    const g = sourceGroup(e.relDir);
    counts.set(g, (counts.get(g) ?? 0) + 1);
  }
  return [...counts]
    .map(([name, count]) => ({ name, count }))
    .sort((a, b) => b.count - a.count || a.name.localeCompare(b.name, "de"));
}

/** Photos (screenshots count as photos) and videos. */
export function mediaCounts(entries: Entry[]): { photos: number; videos: number } {
  let videos = 0;
  for (const e of entries) if (e.kind === "video") videos++;
  return { photos: entries.length - videos, videos };
}

export interface YearCount {
  year: string;
  count: number;
}

/** Sidebar counts: each control counts the entries it stands for under the OTHER filters (media
 * type, sources, year). Source rows are sorted by that count (ties: overall size, then name), so
 * they reorder when media type or year change but never when a source is toggled; years run newest
 * first. Rows stay even when the other filters empty them. */
export function facetCounts(
  entries: Entry[],
  f: MediaFilter,
): {
  media: { all: number; photos: number; videos: number };
  sources: SourceCount[];
  years: YearCount[];
  /** Count for "Alle Jahre". */
  allYears: number;
} {
  const bySource = new Map<string, number>();
  const byYear = new Map<string, number>();
  const allYears = new Set<string>();
  let photos = 0;
  let videos = 0;
  let inYears = 0;
  for (const e of entries) {
    const g = sourceGroup(e.relDir);
    const y = entryYear(e);
    allYears.add(y);
    const mediaOk = mediaMatches(e, f.media);
    const sourceOk = !f.disabledSources.has(g);
    const yearOk = f.year === null || y === f.year;
    if (sourceOk && yearOk) {
      if (e.kind === "video") videos++;
      else photos++;
    }
    if (mediaOk && yearOk) bySource.set(g, (bySource.get(g) ?? 0) + 1);
    if (mediaOk && sourceOk) {
      byYear.set(y, (byYear.get(y) ?? 0) + 1);
      inYears++;
    }
  }
  return {
    media: { all: photos + videos, photos, videos },
    sources: sourceCounts(entries)
      .map((s, rank) => ({ name: s.name, count: bySource.get(s.name) ?? 0, rank }))
      .sort((a, b) => b.count - a.count || a.rank - b.rank)
      .map(({ name, count }) => ({ name, count })),
    years: [...allYears].sort((a, b) => b.localeCompare(a)).map((year) => ({ year, count: byYear.get(year) ?? 0 })),
    allYears: inYears,
  };
}
