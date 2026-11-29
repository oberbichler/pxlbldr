import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { buildRows, filterEntries } from "./layout";

function e(id: number, day: string, over: Partial<Entry> = {}): Entry {
  return {
    id, members: [id], name: `p${id}.jpg`, relDir: "DCIM/Camera/", kind: "photo",
    motion: false, raw: false, day, sortMs: 0, totalSize: 1, width: 1, height: 1,
    orientation: 1, ...over,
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
      { kind: "month", label: "November 2026" },
      { kind: "day", day: "2026-11-28", label: "Sa., 28. Nov.", entryIds: [1, 2, 3, 4, 5, 6, 7, 8, 9] },
      { kind: "tiles", day: "2026-11-28", entryIds: [1, 2, 3, 4] },
      { kind: "tiles", day: "2026-11-28", entryIds: [5, 6, 7, 8] },
      { kind: "tiles", day: "2026-11-28", entryIds: [9] },
      { kind: "day", day: "2026-11-27", label: "Fr., 27. Nov.", entryIds: [10] },
      { kind: "tiles", day: "2026-11-27", entryIds: [10] },
      { kind: "month", label: "Oktober 2026" },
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
    e(4, "2026-11-28", { relDir: "Android/media/com.whatsapp/WhatsApp/Media/" }),
    e(5, "2026-11-28", { relDir: "Download/" }),
  ];
  const ids = (x: Entry[]) => x.map((v) => v.id);
  it("all/all keeps everything", () => {
    expect(ids(filterEntries(list, "all", "all"))).toEqual([1, 2, 3, 4, 5]);
  });
  it("filters by kind", () => {
    expect(ids(filterEntries(list, "video", "all"))).toEqual([2]);
    expect(ids(filterEntries(list, "screenshot", "all"))).toEqual([3]);
  });
  it("filters by source", () => {
    expect(ids(filterEntries(list, "all", "camera"))).toEqual([1, 2]);
    expect(ids(filterEntries(list, "all", "whatsapp"))).toEqual([4]);
    expect(ids(filterEntries(list, "all", "screenshots"))).toEqual([3]);
    expect(ids(filterEntries(list, "all", "other"))).toEqual([5]);
  });
  it("combines kind and source", () => {
    expect(ids(filterEntries(list, "photo", "camera"))).toEqual([1]);
  });
});
