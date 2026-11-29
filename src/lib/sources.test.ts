import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { mediaCounts, sourceCounts, sourceGroup } from "./sources";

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
