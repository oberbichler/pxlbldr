// Google-Photos-style timeline rail at the right edge of the grid: years and months placed at the
// position the scrollbar would have when that month's heading is at the top.
import type { Row } from "./layout";

export interface MonthMark {
  /** `YYYY-MM`. */
  month: string;
  /** Content offset (px) of the month heading. */
  offset: number;
}

/** Content offsets of all month headings; `sizeOf(i)` is the row height, `start` the top padding. */
export function monthOffsets(rows: Row[], sizeOf: (i: number) => number, start: number): MonthMark[] {
  const out: MonthMark[] = [];
  let y = start;
  rows.forEach((r, i) => {
    if (r.kind === "month") out.push({ month: r.month, offset: y });
    y += sizeOf(i);
  });
  return out;
}

/** Rail position (0 … railH) for a scroll position. */
export function scrollToRail(scrollTop: number, maxScroll: number, railH: number): number {
  if (maxScroll <= 0) return 0;
  return (Math.min(Math.max(scrollTop, 0), maxScroll) / maxScroll) * railH;
}

/** Scroll position for a rail position. */
export function railToScroll(y: number, maxScroll: number, railH: number): number {
  if (railH <= 0) return 0;
  return (Math.min(Math.max(y, 0), railH) / railH) * Math.max(0, maxScroll);
}

/** The month shown at the top of the viewport at `scrollTop` (the last heading at or above it). */
export function monthAt(months: MonthMark[], scrollTop: number): string | null {
  if (months.length === 0) return null;
  // Small slack so a heading that was just scrolled to counts as reached.
  const y = scrollTop + 2;
  let lo = 0;
  let hi = months.length - 1;
  let best = 0;
  while (lo <= hi) {
    const mid = (lo + hi) >> 1;
    if (months[mid].offset <= y) {
      best = mid;
      lo = mid + 1;
    } else hi = mid - 1;
  }
  return months[best].month;
}

export interface RailMarks {
  /** Year labels (newest first, top to bottom), only where there is room. */
  years: { year: string; y: number }[];
  /** Month dots, only where they do not crowd each other or a year label. */
  dots: { month: string; y: number }[];
}

/** Places year labels and month dots on a rail of height `railH`. */
export function railMarks(
  months: MonthMark[],
  maxScroll: number,
  railH: number,
  yearGap = 20,
  dotGap = 6,
): RailMarks {
  const years: RailMarks["years"] = [];
  const dots: RailMarks["dots"] = [];
  let lastYear = "";
  let lastLabelY = -Infinity;
  let lastDotY = -Infinity;
  for (const m of months) {
    const y = scrollToRail(m.offset, maxScroll, railH);
    const year = m.month.slice(0, 4);
    if (year !== lastYear) {
      lastYear = year;
      // The first month of a year (newest first: its latest month) carries the label.
      if (y - lastLabelY >= yearGap) {
        years.push({ year, y });
        lastLabelY = y;
        lastDotY = y;
        continue;
      }
    }
    if (y - lastDotY >= dotGap && y - lastLabelY >= yearGap / 2) {
      dots.push({ month: m.month, y });
      lastDotY = y;
    }
  }
  return { years, dots };
}

const monthLabel = new Intl.DateTimeFormat("de-DE", { month: "long", year: "numeric" });

/** `2026-11` → `November 2026`. */
export function formatMonth(month: string): string {
  const [y, m] = month.split("-").map(Number);
  return monthLabel.format(new Date(y, m - 1, 1));
}
