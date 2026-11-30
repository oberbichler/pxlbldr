import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { buildRows, filterEntries } from "./layout";

function e(id: number, day: string, over: Partial<Entry> = {}): Entry {
  return {
    id, members: [id], name: `p${id}.jpg`, relDir: "DCIM/Camera/", mime: "image/jpeg", kind: "photo",
    motion: false, raw: false, day, sortMs: 0, totalSize: 1, width: 1, height: 1,
    orientation: 1, durationMs: null, ...over,
  };
}

describe("buildRows", () => {
  it("returns no rows for no entries", () => {
    expect(buildRows([], 4)).toEqual([]);
  });

  it("groups by month and day and chunks tiles", () => {
    const entries = [
      ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((i) => e(i, "2026-11-28")),
      e(10, "2026-11-27"),
      e(11, "2026-10-31"),
    ];
    const rows = buildRows(entries, 4);
    expect(rows).toEqual([
      { kind: "month", month: "2026-11", label: "November 2026" },
      { kind: "day", day: "2026-11-28", label: "Sa., 28. Nov.", entryIds: [1, 2, 3, 4, 5, 6, 7, 8, 9] },
      { kind: "tiles", day: "2026-11-28", entryIds: [1, 2, 3, 4] },
      { kind: "tiles", day: "2026-11-28", entryIds: [5, 6, 7, 8] },
      { kind: "tiles", day: "2026-11-28", entryIds: [9] },
      { kind: "day", day: "2026-11-27", label: "Fr., 27. Nov.", entryIds: [10] },
      { kind: "tiles", day: "2026-11-27", entryIds: [10] },
      { kind: "month", month: "2026-10", label: "Oktober 2026" },
      { kind: "day", day: "2026-10-31", label: "Sa., 31. Okt.", entryIds: [11] },
      { kind: "tiles", day: "2026-10-31", entryIds: [11] },
    ]);
  });
});

describe("filterEntries", () => {
  const list = [
    e(1, "2026-11-28"),
    e(2, "2026-11-28", { kind: "video" }),
    e(3, "2026-11-28", { kind: "screenshot", relDir: "Pictures/Screenshots/" }),
    e(4, "2026-11-28", { relDir: "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Images/" }),
    e(5, "2026-11-28", { relDir: "Download/" }),
    e(6, "2026-11-28", { kind: "video", relDir: "Android/media/com.whatsapp/WhatsApp/Media/WhatsApp Video/" }),
  ];
  const none = new Set<string>();
  const ids = (x: Entry[]) => x.map((v) => v.id);
  it("everything on keeps everything", () => {
    expect(ids(filterEntries(list, { photos: true, videos: true, disabledSources: none, disabledYears: none }))).toEqual([1, 2, 3, 4, 5, 6]);
  });
  it("media toggles (screenshots are photos)", () => {
    expect(ids(filterEntries(list, { photos: false, videos: true, disabledSources: none, disabledYears: none }))).toEqual([2, 6]);
    expect(ids(filterEntries(list, { photos: true, videos: false, disabledSources: none, disabledYears: none }))).toEqual([1, 3, 4, 5]);
    expect(filterEntries(list, { photos: false, videos: false, disabledSources: none, disabledYears: none })).toEqual([]);
  });
  it("disabled sources are hidden", () => {
    const off = new Set(["Kamera", "WhatsApp Bilder"]);
    expect(ids(filterEntries(list, { photos: true, videos: true, disabledSources: off, disabledYears: none }))).toEqual([3, 5, 6]);
  });
  it("disabled years are hidden", () => {
    const mixed = [e(1, "2026-01-01"), e(2, "2025-12-31"), e(3, "2024-06-01")];
    const f = { photos: true, videos: true, disabledSources: none, disabledYears: new Set(["2025"]) };
    expect(ids(filterEntries(mixed, f))).toEqual([1, 3]);
  });
  it("combines media and sources", () => {
    const off = new Set(["Kamera"]);
    expect(ids(filterEntries(list, { photos: false, videos: true, disabledSources: off, disabledYears: none }))).toEqual([6]);
  });
});
