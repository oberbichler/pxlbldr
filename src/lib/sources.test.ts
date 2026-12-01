import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { facetCounts, mediaCounts, sourceCounts, sourceGroup } from "./sources";

const WA = "Android/media/com.whatsapp/WhatsApp/Media/";

describe("sourceGroup", () => {
  it.each([
    ["DCIM/Camera/", "Kamera"],
    ["DCIM/PhotosEditor/", "Bearbeitet"],
    ["Pictures/Screenshots/", "Screenshots"],
    ["DCIM/Screenshots/", "Screenshots"],
    [`${WA}WhatsApp Images/`, "WhatsApp Bilder"],
    [`${WA}WhatsApp Video/`, "WhatsApp Videos"],
    [`${WA}WhatsApp Animated Gifs/`, "WhatsApp GIFs"],
    ["Pictures/WhatsApp/", "WhatsApp (gespeichert)"],
    ["Download/", "Downloads"],
    ["Download/Foxit/Debug_Thumbnail/", "Downloads"],
    ["Movies/", "Filme"],
    ["Pictures/", "Bilder"],
    ["Pictures/Kleinanzeigen/", "Kleinanzeigen"],
    ["Pictures/Bluesky/", "Bluesky"],
    ["Pictures/Signal/", "Signal"],
    ["Pictures/Snapseed/", "Snapseed"],
    ["DCIM/", "DCIM"],
    ["DCIM", "DCIM"],
    ["", "Speicher"],
  ])("%s → %s", (dir, name) => {
    expect(sourceGroup(dir)).toBe(name);
  });
});

function e(id: number, relDir: string, kind: Entry["kind"] = "photo"): Entry {
  return {
    id, members: [id], name: `p${id}.jpg`, relDir, mime: "image/jpeg", kind, motion: false, raw: false,
    day: "2026-11-28", sortMs: 0, totalSize: 1, width: 1, height: 1, orientation: 0, durationMs: null,
  };
}

describe("sourceCounts / mediaCounts", () => {
  const list = [
    e(1, "DCIM/Camera/"), e(2, "DCIM/Camera/", "video"), e(3, `${WA}WhatsApp Images/`),
    e(4, `${WA}WhatsApp Images/`), e(5, `${WA}WhatsApp Images/`), e(6, "Pictures/Screenshots/", "screenshot"),
    e(7, "Download/"), e(8, "Download/x/"),
  ];
  it("sorts by count desc, then name", () => {
    expect(sourceCounts(list)).toEqual([
      { name: "WhatsApp Bilder", count: 3 },
      { name: "Downloads", count: 2 },
      { name: "Kamera", count: 2 },
      { name: "Screenshots", count: 1 },
    ]);
    expect(sourceCounts([])).toEqual([]);
  });
  it("counts screenshots as photos", () => {
    expect(mediaCounts(list)).toEqual({ photos: 7, videos: 1 });
  });
});

describe("facetCounts", () => {
  const y = (x: Entry, day: string): Entry => ({ ...x, day });
  const list = [
    y(e(1, "DCIM/Camera/"), "2026-01-02"), y(e(2, "DCIM/Camera/", "video"), "2025-05-05"),
    y(e(3, "Download/"), "2026-03-03"), y(e(4, "Download/", "video"), "2024-12-31"),
  ];
  const none = { media: "all" as const, disabledSources: new Set<string>(), year: null };
  it("equals the totals without filters; years newest first", () => {
    expect(facetCounts(list, none)).toEqual({
      media: { all: 4, photos: 2, videos: 2 },
      sources: [{ name: "Downloads", count: 2 }, { name: "Kamera", count: 2 }],
      years: [{ year: "2026", count: 2 }, { year: "2025", count: 1 }, { year: "2024", count: 1 }],
      allYears: 4,
    });
  });
  it("each control follows the other filters", () => {
    const r = facetCounts(list, { ...none, media: "photos", disabledSources: new Set(["Downloads"]) });
    expect(r.media).toEqual({ all: 2, photos: 1, videos: 1 });
    expect(r.sources).toEqual([{ name: "Downloads", count: 1 }, { name: "Kamera", count: 1 }]);
    // Rows stay (in total order) even when a filter empties them.
    expect(r.years).toEqual([{ year: "2026", count: 1 }, { year: "2025", count: 0 }, { year: "2024", count: 0 }]);
    expect(r.allYears).toBe(1);
    const r2 = facetCounts(list, { ...none, year: "2026" });
    expect(r2.media).toEqual({ all: 2, photos: 2, videos: 0 });
    expect(r2.sources).toEqual([{ name: "Downloads", count: 1 }, { name: "Kamera", count: 1 }]);
    expect(r2.years[0]).toEqual({ year: "2026", count: 2 });
  });
  it("sorts sources by the current count, unaffected by source toggles", () => {
    const more = [
      ...list,
      y(e(5, "Movies/", "video"), "2026-01-01"), y(e(6, "Movies/", "video"), "2026-01-01"),
      y(e(7, "Movies/", "video"), "2026-01-01"),
      y(e(8, "Pictures/Screenshots/"), "2026-01-01"), y(e(9, "Pictures/Screenshots/"), "2026-01-01"),
      y(e(10, "Pictures/Screenshots/"), "2026-01-01"), y(e(11, "Pictures/Screenshots/"), "2026-01-01"),
    ];
    const names = (f: Parameters<typeof facetCounts>[1]) => facetCounts(more, f).sources.map((s) => `${s.name} ${s.count}`);
    expect(names(none)).toEqual(["Screenshots 4", "Filme 3", "Downloads 2", "Kamera 2"]);
    expect(names({ ...none, media: "videos" })).toEqual(["Filme 3", "Downloads 1", "Kamera 1", "Screenshots 0"]);
    expect(names({ ...none, media: "videos", disabledSources: new Set(["Filme", "Kamera"]) }))
      .toEqual(names({ ...none, media: "videos" }));
  });
});
