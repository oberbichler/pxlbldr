import { describe, expect, it } from "vitest";
import type { Entry } from "../types";
import { DEFAULT_TEMPLATE, PRESETS, insertToken, pickSamples, templateParts } from "./template";

function entry(id: number, relDir: string, name = `${id}.jpg`): Entry {
  return {
    id, members: [id], name, relDir, mime: "image/jpeg", kind: "photo", motion: false, raw: false,
    day: "2026-11-29", sortMs: id * 1000, totalSize: 1, width: 1, height: 1, orientation: 0, durationMs: null,
  };
}

describe("insertToken", () => {
  it("inserts at the caret and replaces a selection", () => {
    expect(insertToken("%Y/", 3, 3, "N")).toEqual({ value: "%Y/%N", caret: 5 });
    expect(insertToken("abXYcd", 2, 4, "m")).toEqual({ value: "ab%mcd", caret: 4 });
  });
  it("clamps out-of-range positions", () => {
    expect(insertToken("ab", 9, 1, "d")).toEqual({ value: "ab%d", caret: 4 });
  });
});

describe("templateParts", () => {
  it("splits text, placeholders and separators", () => {
    expect(templateParts("Fotos %Y/%m 100%%")).toEqual([
      { kind: "text", text: "Fotos " },
      { kind: "token", text: "%Y" },
      { kind: "sep", text: "/" },
      { kind: "token", text: "%m" },
      { kind: "text", text: " 100%%" },
    ]);
  });
  it("keeps a trailing lone percent as text", () => {
    expect(templateParts("a%")).toEqual([{ kind: "text", text: "a%" }]);
  });
});

describe("pickSamples", () => {
  const all = [entry(1, "DCIM/Camera/"), entry(2, "DCIM/Camera/"), entry(3, "Pictures/Screenshots/"), entry(4, "Movies/")];
  it("prefers the selection", () => {
    expect(pickSamples([all[1]], all).map((s) => s.name)).toEqual(["2.jpg"]);
  });
  it("otherwise takes one entry per source", () => {
    expect(pickSamples([], all).map((s) => s.name)).toEqual(["1.jpg", "3.jpg", "4.jpg"]);
    expect(pickSamples([], all, 2)).toHaveLength(2);
  });
});

it("first preset is the default layout", () => {
  expect(PRESETS[0].template).toBe(DEFAULT_TEMPLATE);
  expect(DEFAULT_TEMPLATE).toBe("%Y/%Y-%m-%d/%N");
});
