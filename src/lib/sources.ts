// Source groups (where on the phone an entry lives) for the sidebar.
import type { Entry } from "../types";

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

/** Sidebar counts that follow the other filter: media counts among enabled sources, source
 * counts among enabled media types. Rows keep the order (and presence) of `sourceCounts`. */
export function facetCounts(
  entries: Entry[],
  photosOn: boolean,
  videosOn: boolean,
  disabledSources: ReadonlySet<string>,
): { media: { photos: number; videos: number }; sources: SourceCount[] } {
  const bySource = new Map<string, number>();
  let photos = 0;
  let videos = 0;
  for (const e of entries) {
    const g = sourceGroup(e.relDir);
    const video = e.kind === "video";
    if (!disabledSources.has(g)) {
      if (video) videos++;
      else photos++;
    }
    if (video ? videosOn : photosOn) bySource.set(g, (bySource.get(g) ?? 0) + 1);
  }
  return {
    media: { photos, videos },
    sources: sourceCounts(entries).map((s) => ({ name: s.name, count: bySource.get(s.name) ?? 0 })),
  };
}
