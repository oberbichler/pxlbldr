import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { aspect, buildRows, filterEntries, justify } from "./layout";

function e(id: number, day: string, over: Partial<Entry> = {}): Entry {
  return {
    id, members: [id], name: `p${id}.jpg`, relDir: "DCIM/Camera/", mime: "image/jpeg", kind: "photo",
    motion: false, raw: false, day, sortMs: 0, totalSize: 1, width: 1, height: 1,
    orientation: 1, durationMs: null, ...over,
  };
}

describe("buildRows", () => {
  it("returns no rows for no entries", () => {
    expect(buildRows([], 412, 100, 4)).toEqual([]);
  });

  it("groups by month and day and chunks tiles", () => {
    const entries = [
      ...[1, 2, 3, 4, 5, 6, 7, 8, 9].map((i) => e(i, "2026-11-28")),
      e(10, "2026-11-27"),
      e(11, "2026-10-31"),
    ];
    // Square entries, 412 px = 4 × 100 + 3 gaps: four per row.
    const rows = buildRows(entries, 412, 100, 4);
    expect(rows).toEqual([
      { kind: "year", year: "2026", entryIds: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11] },
      { kind: "month", month: "2026-11", label: "November 2026", entryIds: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] },
      { kind: "day", day: "2026-11-28", label: "Sa., 28. Nov.", entryIds: [1, 2, 3, 4, 5, 6, 7, 8, 9] },
      { kind: "tiles", day: "2026-11-28", entryIds: [1, 2, 3, 4], height: 100, widths: [100, 100, 100, 100] },
      { kind: "tiles", day: "2026-11-28", entryIds: [5, 6, 7, 8], height: 100, widths: [100, 100, 100, 100] },
      { kind: "tiles", day: "2026-11-28", entryIds: [9], height: 100, widths: [100] },
      { kind: "day", day: "2026-11-27", label: "Fr., 27. Nov.", entryIds: [10] },
      { kind: "tiles", day: "2026-11-27", entryIds: [10], height: 100, widths: [100] },
      { kind: "month", month: "2026-10", label: "Oktober 2026", entryIds: [11] },
      { kind: "day", day: "2026-10-31", label: "Sa., 31. Okt.", entryIds: [11] },
      { kind: "tiles", day: "2026-10-31", entryIds: [11], height: 100, widths: [100] },
    ]);
  });
});

describe("justify", () => {
  it("fills full rows exactly and keeps the last row at the target height", () => {
    const rows = justify([1.5, 0.75, 1.5, 1, 1.33], 600, 160, 4);
    for (const r of rows.slice(0, -1)) {
      expect(r.widths.reduce((a, b) => a + b, 0) + 4 * (r.count - 1)).toBe(600);
    }
    const last = rows[rows.length - 1];
    expect(rows.reduce((n, r) => n + r.count, 0)).toBe(5);
    expect(last.height === 160 || last.widths.reduce((a, b) => a + b, 0) + 4 * (last.count - 1) === 600).toBe(true);
  });
  it("a wide panorama alone gets a lower row", () => {
    const [r] = justify([3], 300, 160, 4);
    expect(r).toEqual({ start: 0, count: 1, height: 100, widths: [300] });
  });
  it("is empty for no items", () => {
    expect(justify([], 600, 160, 4)).toEqual([]);
  });
});

describe("aspect", () => {
  it("swaps sides for 90/270, clamps extremes, defaults to square", () => {
    expect(aspect(e(1, "2026-01-01", { width: 4000, height: 3000 }))).toBeCloseTo(4 / 3);
    expect(aspect(e(1, "2026-01-01", { width: 4000, height: 3000, orientation: 90 }))).toBeCloseTo(3 / 4);
    expect(aspect(e(1, "2026-01-01", { width: 10000, height: 1000 }))).toBe(3);
    expect(aspect(e(1, "2026-01-01", { width: 0, height: 0 }))).toBe(1);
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
    expect(ids(filterEntries(list, { media: "all", disabledSources: none, year: null }))).toEqual([1, 2, 3, 4, 5, 6]);
  });
  it("media toggles (screenshots are photos)", () => {
    expect(ids(filterEntries(list, { media: "videos", disabledSources: none, year: null }))).toEqual([2, 6]);
    expect(ids(filterEntries(list, { media: "photos", disabledSources: none, year: null }))).toEqual([1, 3, 4, 5]);
  });
  it("disabled sources are hidden", () => {
    const off = new Set(["Kamera", "WhatsApp Bilder"]);
    expect(ids(filterEntries(list, { media: "all", disabledSources: off, year: null }))).toEqual([3, 5, 6]);
  });
  it("a chosen year shows only that year", () => {
    const mixed = [e(1, "2026-01-01"), e(2, "2025-12-31"), e(3, "2024-06-01")];
    const f = { media: "all" as const, disabledSources: none, year: "2025" };
    expect(ids(filterEntries(mixed, f))).toEqual([2]);
  });
  it("combines media and sources", () => {
    const off = new Set(["Kamera"]);
    expect(ids(filterEntries(list, { media: "videos", disabledSources: off, year: null }))).toEqual([6]);
  });
});
