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

export interface RailScale {
  /** Rail position (0 … railH) for a scroll position. */
  toRail: (scrollTop: number) => number;
  /** Scroll position for a rail position. */
  toScroll: (y: number) => number;
  /** Month a rail position stands for (also inside years that share the last screen). */
  monthAtRail: (y: number) => string | null;
  /** Year labels (newest first, top to bottom). */
  years: { year: string; y: number }[];
  /** Month dots, only where they do not crowd each other or a year label. */
  dots: { month: string; y: number }[];
}

interface Band {
  year: string;
  months: MonthMark[];
  s0: number;
  len: number;
  y0: number;
  px: number;
}

/** Rail layout: every year gets a band of at least `minYear` px (so each year has its label, also
 * the old ones that all sit in the last screen and share one scroll position); the remaining
 * height is split by each year's share of the scroll range. Linear inside a band. */
export function railScale(months: MonthMark[], maxScroll: number, railH: number, minYear = 20, dotGap = 6): RailScale {
  const groups: { year: string; months: MonthMark[] }[] = [];
  for (const m of months) {
    const year = m.month.slice(0, 4);
    const last = groups[groups.length - 1];
    if (last?.year === year) last.months.push(m);
    else groups.push({ year, months: [m] });
  }
  const clampS = (v: number) => Math.min(Math.max(v, 0), Math.max(0, maxScroll));
  const n = groups.length;
  const minPx = n > 0 ? Math.min(minYear, railH / n) : 0;
  const spare = Math.max(0, railH - n * minPx);
  const bands: Band[] = [];
  let y = 0;
  groups.forEach((g, i) => {
    const s0 = clampS(g.months[0].offset);
    const s1 = i + 1 < n ? clampS(groups[i + 1].months[0].offset) : Math.max(0, maxScroll);
    const len = Math.max(0, s1 - s0);
    const px = minPx + (maxScroll > 0 ? (spare * len) / maxScroll : spare / Math.max(1, n));
    bands.push({ year: g.year, months: g.months, s0, len, y0: y, px });
    y += px;
  });

  const toRail = (scrollTop: number) => {
    if (bands.length === 0 || maxScroll <= 0) return 0;
    const st = clampS(scrollTop);
    if (st >= maxScroll) return railH;
    for (const b of bands) {
      if (st < b.s0 + b.len) return b.y0 + (b.len > 0 ? ((st - b.s0) / b.len) * b.px : 0);
    }
    return railH;
  };
  const bandAt = (yy: number) => bands.find((b) => yy < b.y0 + b.px) ?? bands[bands.length - 1];
  const toScroll = (yy: number) => {
    if (bands.length === 0) return 0;
    const b = bandAt(Math.min(Math.max(yy, 0), railH));
    const f = b.px > 0 ? Math.min(1, Math.max(0, (yy - b.y0) / b.px)) : 0;
    return clampS(b.s0 + f * b.len);
  };
  const monthAtRail = (yy: number) => {
    if (bands.length === 0) return null;
    const b = bandAt(Math.min(Math.max(yy, 0), railH));
    if (b.len > 0) return monthAt(b.months, b.s0 + ((yy - b.y0) / b.px) * b.len) ?? b.months[0].month;
    // Year inside the last screen: spread its months evenly over the band.
    const k = Math.min(b.months.length - 1, Math.max(0, Math.floor(((yy - b.y0) / b.px) * b.months.length)));
    return b.months[k].month;
  };

  const years = bands.map((b) => ({ year: b.year, y: b.y0 }));
  const dots: RailScale["dots"] = [];
  for (const b of bands) {
    let lastY = b.y0;
    b.months.slice(1).forEach((m, k) => {
      const my =
        b.len > 0 ? b.y0 + ((Math.min(m.offset, b.s0 + b.len) - b.s0) / b.len) * b.px : b.y0 + ((k + 1) / b.months.length) * b.px;
      if (my - lastY >= dotGap && my - b.y0 >= minYear / 2 && b.y0 + b.px - my >= 2) {
        dots.push({ month: m.month, y: my });
        lastY = my;
      }
    });
  }
  return { toRail, toScroll, monthAtRail, years, dots };
}

const monthLabel = new Intl.DateTimeFormat("de-DE", { month: "long", year: "numeric" });

/** `2026-11` → `November 2026`. */
export function formatMonth(month: string): string {
  const [y, m] = month.split("-").map(Number);
  return monthLabel.format(new Date(y, m - 1, 1));
}
