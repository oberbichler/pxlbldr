import { describe, expect, it } from "vitest";
import {
  AUTO_HIDE_MS, FIT, MAX_ZOOM, chromeVisible, clampPan, clampZoom, fitSize, nextAfterRemoval, toggleZoom,
  wheelZoomFactor, zoomAround,
} from "./viewer";

describe("nextAfterRemoval", () => {
  const order = [1, 2, 3, 4, 5];
  it("advances to the next existing entry", () => {
    const gone = new Set([3]);
    expect(nextAfterRemoval(order, 3, (id) => !gone.has(id))).toBe(4);
    const gone2 = new Set([3, 4]);
    expect(nextAfterRemoval(order, 3, (id) => !gone2.has(id))).toBe(5);
  });
  it("falls back to the previous entry when it was the last", () => {
    const gone = new Set([4, 5]);
    expect(nextAfterRemoval(order, 5, (id) => !gone.has(id))).toBe(3);
  });
  it("returns null when nothing is left or the id is unknown", () => {
    expect(nextAfterRemoval(order, 3, () => false)).toBeNull();
    expect(nextAfterRemoval(order, 99, () => true)).toBeNull();
    expect(nextAfterRemoval([], 1, () => true)).toBeNull();
  });
});

const box = { w: 1000, h: 800 };

describe("zoom math", () => {
  it("clamps the scale to 1–4", () => {
    expect(clampZoom(0.3)).toBe(1);
    expect(clampZoom(9)).toBe(MAX_ZOOM);
    expect(clampZoom(2.5)).toBe(2.5);
    expect(clampZoom(NaN)).toBe(1);
  });
  it("fits without upscaling", () => {
    expect(fitSize({ w: 4000, h: 3000 }, box)).toEqual({ w: 1000, h: 750 });
    expect(fitSize({ w: 3000, h: 4000 }, box)).toEqual({ w: 600, h: 800 });
    expect(fitSize({ w: 200, h: 100 }, box)).toEqual({ w: 200, h: 100 });
    expect(fitSize({ w: 0, h: 100 }, box)).toEqual({ w: 0, h: 0 });
  });
  it("keeps the point under the cursor fixed", () => {
    const fit = { w: 1000, h: 750 };
    const p = { x: 200, y: 100 };
    const v = zoomAround(FIT, 2, p, fit, box);
    expect(v.s).toBe(2);
    // image point under p before: (p - t) / s = p; after: t + s * p must equal p
    expect(v.x + 2 * 200).toBeCloseTo(200);
    expect(v.y + 2 * 100).toBeCloseTo(100);
  });
  it("zooming back to 1 resets the pan", () => {
    expect(zoomAround({ s: 3, x: 50, y: -20 }, 0.5, { x: 0, y: 0 }, { w: 1000, h: 750 }, box)).toEqual(FIT);
  });
  it("clamps the pan so the image keeps covering the box", () => {
    const fit = { w: 1000, h: 750 };
    expect(clampPan({ s: 2, x: 5000, y: -5000 }, fit, box)).toEqual({ s: 2, x: 500, y: -350 });
    // narrower than the box: stays centered horizontally
    expect(clampPan({ s: 1.2, x: 300, y: 0 }, { w: 600, h: 800 }, box).x).toBe(0);
  });
  it("double-click toggles fit and 100 %", () => {
    const natural = { w: 4000, h: 3000 };
    const fit = fitSize(natural, box);
    const z = toggleZoom(FIT, { x: 0, y: 0 }, natural, fit, box);
    expect(z.s).toBe(MAX_ZOOM); // 100 % would be 4×
    expect(toggleZoom(z, { x: 0, y: 0 }, natural, fit, box)).toEqual(FIT);
    const small = { w: 900, h: 600 };
    expect(toggleZoom(FIT, { x: 0, y: 0 }, small, fitSize(small, box), box).s).toBe(2);
  });
  it("wheel factor: up zooms in, down zooms out, pinch is more sensitive", () => {
    expect(wheelZoomFactor(-100, 0, false)).toBeGreaterThan(1);
    expect(wheelZoomFactor(100, 0, false)).toBeLessThan(1);
    expect(wheelZoomFactor(-10, 0, true)).toBeGreaterThan(wheelZoomFactor(-10, 0, false));
    expect(wheelZoomFactor(-1e6, 0, false)).toBeCloseTo(Math.exp(0.4));
  });
});

describe("chromeVisible", () => {
  it("hides after the idle time unless pinned", () => {
    expect(chromeVisible(0, AUTO_HIDE_MS - 1, false)).toBe(true);
    expect(chromeVisible(0, AUTO_HIDE_MS, false)).toBe(false);
    expect(chromeVisible(0, 99_999, true)).toBe(true);
  });
});
