import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { pct, storageSplit } from "./storage";

const e = (id: number, kind: Entry["kind"], totalSize: number): Entry => ({
  id, members: [id], name: `${id}`, relDir: "DCIM/Camera/", mime: "image/jpeg", kind, motion: false, raw: false,
  day: "2026-11-29", sortMs: 0, totalSize, width: 1, height: 1, orientation: 0, durationMs: null,
});

describe("storageSplit", () => {
  it("splits used space into photos, videos and the rest", () => {
    const s = storageSplit([e(1, "photo", 30), e(2, "screenshot", 10), e(3, "video", 20)], { totalBytes: 200, freeBytes: 50 });
    expect(s).toEqual({ total: 200, photos: 40, videos: 20, other: 90, free: 50 });
  });
  it("scales the library down when it exceeds the used space", () => {
    const s = storageSplit([e(1, "photo", 300), e(2, "video", 100)], { totalBytes: 200, freeBytes: 0 })!;
    expect(s.photos + s.videos).toBe(200);
    expect(s.other).toBe(0);
  });
  it("is null without storage info", () => {
    expect(storageSplit([], null)).toBeNull();
    expect(storageSplit([], { totalBytes: 0, freeBytes: 0 })).toBeNull();
  });
});

it("pct keeps a sliver for tiny parts", () => {
  expect(pct(0, 100)).toBe(0);
  expect(pct(1, 10_000)).toBe(0.6);
  expect(pct(25, 100)).toBe(25);
});
