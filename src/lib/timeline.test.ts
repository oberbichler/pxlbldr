import { describe, expect, it } from "vitest";
import type { Row } from "./layout";
import { formatMonth, monthAt, monthOffsets, railScale, railToScroll, scrollToRail, type MonthMark } from "./timeline";

const rows: Row[] = [
  { kind: "month", month: "2026-11", label: "", entryIds: [] },
  { kind: "day", day: "2026-11-29", label: "", entryIds: [1] },
  { kind: "tiles", day: "2026-11-29", entryIds: [1], height: 96, widths: [96] },
  { kind: "month", month: "2026-10", label: "", entryIds: [] },
  { kind: "day", day: "2026-10-01", label: "", entryIds: [2] },
  { kind: "tiles", day: "2026-10-01", entryIds: [2], height: 96, widths: [96] },
  { kind: "month", month: "2025-12", label: "", entryIds: [] },
];
const size = (i: number) => (rows[i].kind === "month" ? 44 : rows[i].kind === "day" ? 40 : 100);

describe("monthOffsets", () => {
  it("accumulates row heights from the top padding", () => {
    expect(monthOffsets(rows, size, 12)).toEqual([
      { month: "2026-11", offset: 12 },
      { month: "2026-10", offset: 196 },
      { month: "2025-12", offset: 380 },
    ]);
  });
});

describe("rail mapping", () => {
  it("is linear in the scroll range and clamps", () => {
    expect(scrollToRail(500, 1000, 200)).toBe(100);
    expect(scrollToRail(-5, 1000, 200)).toBe(0);
    expect(scrollToRail(5000, 1000, 200)).toBe(200);
    expect(scrollToRail(10, 0, 200)).toBe(0);
    expect(railToScroll(100, 1000, 200)).toBe(500);
    expect(railToScroll(-1, 1000, 200)).toBe(0);
    expect(railToScroll(999, 1000, 200)).toBe(1000);
    expect(railToScroll(10, 1000, 0)).toBe(0);
  });
});

describe("monthAt", () => {
  const months: MonthMark[] = [
    { month: "2026-11", offset: 12 },
    { month: "2026-10", offset: 196 },
    { month: "2025-12", offset: 380 },
  ];
  it("finds the last heading at or above the scroll position", () => {
    expect(monthAt(months, 0)).toBe("2026-11");
    expect(monthAt(months, 195)).toBe("2026-10");
    expect(monthAt(months, 300)).toBe("2026-10");
    expect(monthAt(months, 10_000)).toBe("2025-12");
    expect(monthAt([], 0)).toBeNull();
  });
});

describe("railScale", () => {
  // 2026 fills most of the scroll range; 2021 and 2020 both sit in the last screen.
  const months: MonthMark[] = [
    { month: "2026-11", offset: 0 },
    { month: "2026-05", offset: 600 },
    { month: "2025-12", offset: 900 },
    { month: "2021-03", offset: 1200 },
    { month: "2020-07", offset: 1250 },
    { month: "2020-04", offset: 1300 },
  ];
  const sc = railScale(months, 1000, 400, 20);
  it("labels every year, also the ones in the last screen", () => {
    expect(sc.years.map((y) => y.year)).toEqual(["2026", "2025", "2021", "2020"]);
    const ys = sc.years.map((y) => y.y);
    for (let k = 1; k < ys.length; k++) expect(ys[k] - ys[k - 1]).toBeGreaterThanOrEqual(20);
    expect(ys[ys.length - 1]).toBeLessThanOrEqual(380);
  });
  it("maps scroll and rail consistently and monotonically", () => {
    expect(sc.toRail(0)).toBe(0);
    expect(sc.toRail(1000)).toBe(400);
    let prev = -1;
    for (let s = 0; s <= 1000; s += 50) {
      const y = sc.toRail(s);
      expect(y).toBeGreaterThanOrEqual(prev);
      prev = y;
      if (s < 900) expect(Math.abs(sc.toScroll(y) - s)).toBeLessThan(1);
    }
  });
  it("names the month under the pointer, also inside the last screen", () => {
    expect(sc.monthAtRail(0)).toBe("2026-11");
    const y2020 = sc.years[3].y;
    expect(sc.monthAtRail(y2020 + 1)).toBe("2020-07");
    expect(sc.monthAtRail(399)).toBe("2020-04");
  });
  it("is empty without months", () => {
    const e = railScale([], 1000, 400);
    expect(e.years).toEqual([]);
    expect(e.toRail(500)).toBe(0);
    expect(e.monthAtRail(10)).toBeNull();
  });
});

it("formats months in German", () => {
  expect(formatMonth("2026-03")).toBe("März 2026");
});
