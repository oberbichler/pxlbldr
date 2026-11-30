import { describe, expect, it } from "vitest";
import type { Row } from "./layout";
import { formatMonth, monthAt, monthOffsets, railMarks, railToScroll, scrollToRail, type MonthMark } from "./timeline";

const rows: Row[] = [
  { kind: "month", month: "2026-11", label: "" },
  { kind: "day", day: "2026-11-29", label: "", entryIds: [1] },
  { kind: "tiles", day: "2026-11-29", entryIds: [1] },
  { kind: "month", month: "2026-10", label: "" },
  { kind: "day", day: "2026-10-01", label: "", entryIds: [2] },
  { kind: "tiles", day: "2026-10-01", entryIds: [2] },
  { kind: "month", month: "2025-12", label: "" },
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

describe("railMarks", () => {
  it("labels each year once and adds month dots with spacing", () => {
    const months: MonthMark[] = [
      { month: "2026-11", offset: 0 },
      { month: "2026-10", offset: 100 },
      { month: "2026-09", offset: 103 }, // too close to the previous dot
      { month: "2025-12", offset: 500 },
      { month: "2024-06", offset: 505 }, // year too close to 2025: no label, becomes a dot? no – too close
      { month: "2024-05", offset: 900 },
    ];
    const r = railMarks(months, 1000, 1000, 20, 6);
    expect(r.years).toEqual([
      { year: "2026", y: 0 },
      { year: "2025", y: 500 },
    ]);
    expect(r.dots.map((d) => d.month)).toEqual(["2026-10", "2024-05"]);
  });
});

it("formats months in German", () => {
  expect(formatMonth("2026-03")).toBe("März 2026");
});
