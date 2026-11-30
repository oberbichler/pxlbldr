// Phone storage bar: how the user-data partition splits into photos, videos, everything else
// and free space. Photos and videos come from the loaded library, the rest from `df`.
import type { Entry, Library } from "../types";

export interface StorageSplit {
  total: number;
  photos: number;
  videos: number;
  /** Apps, system data, other files, and items in the Android trash. */
  other: number;
  free: number;
}

export function storageSplit(entries: Entry[], storage: Library["storage"]): StorageSplit | null {
  if (!storage || storage.totalBytes <= 0) return null;
  let photos = 0;
  let videos = 0;
  for (const e of entries) {
    if (e.kind === "video") videos += e.totalSize;
    else photos += e.totalSize;
  }
  const total = storage.totalBytes;
  const free = Math.min(Math.max(storage.freeBytes, 0), total);
  const used = total - free;
  // The library can't exceed what is used; scale down if the numbers disagree.
  const media = photos + videos;
  const k = media > used && media > 0 ? used / media : 1;
  photos = Math.round(photos * k);
  videos = Math.round(videos * k);
  return { total, photos, videos, other: Math.max(0, used - photos - videos), free };
}

/** Percent of `total` for a bar segment (at least a sliver when non-zero). */
export function pct(part: number, total: number): number {
  if (total <= 0 || part <= 0) return 0;
  return Math.max(0.6, (part / total) * 100);
}
