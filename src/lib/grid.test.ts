import { describe, expect, it } from "vitest";
import { gridMetrics, pruneSelection } from "./grid";

describe("gridMetrics", () => {
  it("fits as many tiles of the zoom size as possible and stretches them", () => {
    expect(gridMetrics(1000, 160, 4)).toEqual({ perRow: 6, tile: 163 });
  });
  it("always has at least one tile", () => {
    expect(gridMetrics(50, 160, 4).perRow).toBe(1);
    expect(gridMetrics(0, 160, 4).perRow).toBe(1);
  });
  it("exact fit", () => {
    expect(gridMetrics(4 * 100 + 3 * 4, 100, 4)).toEqual({ perRow: 4, tile: 100 });
  });
});

describe("pruneSelection", () => {
  it("keeps the same set when nothing is dropped", () => {
    const sel = new Set([1, 2]);
    expect(pruneSelection(sel, new Set([1, 2, 3]))).toBe(sel);
  });
  it("drops unavailable ids", () => {
    expect([...pruneSelection(new Set([1, 2, 5]), new Set([1, 5]))]).toEqual([1, 5]);
  });
});
