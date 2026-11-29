// Pure helpers for the detail view: navigation after removal, zoom/pan math, chrome auto-hide.

/** Entry to show after `removedId` disappeared from the library: the next one in the old order
 * that still exists, else the closest previous one, else null (close the viewer). */
export function nextAfterRemoval(
  oldOrder: readonly number[],
  removedId: number,
  exists: (id: number) => boolean,
): number | null {
  const i = oldOrder.indexOf(removedId);
  if (i === -1) return null;
  for (let j = i + 1; j < oldOrder.length; j++) if (exists(oldOrder[j])) return oldOrder[j];
  for (let j = i - 1; j >= 0; j--) if (exists(oldOrder[j])) return oldOrder[j];
  return null;
}

export interface Size {
  w: number;
  h: number;
}

/** Zoom state: scale relative to the fitted size, pan offset in px from the centered position. */
export interface View {
  s: number;
  x: number;
  y: number;
}

export const MIN_ZOOM = 1;
export const MAX_ZOOM = 4;
export const FIT: View = { s: 1, x: 0, y: 0 };

export function clampZoom(s: number): number {
  if (!Number.isFinite(s)) return MIN_ZOOM;
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, s));
}

/** Size of `natural` fitted into `box` (contain), never upscaled; 0×0 when unknown. */
export function fitSize(natural: Size, box: Size): Size {
  if (!(natural.w > 0 && natural.h > 0 && box.w > 0 && box.h > 0)) return { w: 0, h: 0 };
  const k = Math.min(1, box.w / natural.w, box.h / natural.h);
  return { w: natural.w * k, h: natural.h * k };
}

/** Keeps the zoomed image covering the box where it is larger than the box, centered otherwise. */
export function clampPan(v: View, fit: Size, box: Size): View {
  const mx = Math.max(0, (v.s * fit.w - box.w) / 2);
  const my = Math.max(0, (v.s * fit.h - box.h) / 2);
  const c = (t: number, m: number) => (m === 0 ? 0 : Math.min(m, Math.max(-m, t)));
  return { s: v.s, x: c(v.x, mx), y: c(v.y, my) };
}

/** Zooms to `scale` keeping the image point under `p` (relative to the box center) in place. */
export function zoomAround(v: View, scale: number, p: { x: number; y: number }, fit: Size, box: Size): View {
  const s = clampZoom(scale);
  if (s === MIN_ZOOM) return FIT;
  const qx = (p.x - v.x) / v.s;
  const qy = (p.y - v.y) / v.s;
  return clampPan({ s, x: p.x - s * qx, y: p.y - s * qy }, fit, box);
}

/** Double-click: back to fit when zoomed, else 100 % (natural pixels) at the click point; for
 * images that already show at 100 % it zooms to 2×. */
export function toggleZoom(v: View, p: { x: number; y: number }, natural: Size, fit: Size, box: Size): View {
  if (v.s > MIN_ZOOM) return FIT;
  const actual = fit.w > 0 ? natural.w / fit.w : 1;
  return zoomAround(v, actual < 1.05 ? 2 : actual, p, fit, box);
}

/** Scale factor for one wheel event: trackpad pinch arrives as ctrl+wheel with small deltas. */
export function wheelZoomFactor(deltaY: number, deltaMode: number, pinch: boolean): number {
  const px = deltaMode === 1 ? deltaY * 16 : deltaMode === 2 ? deltaY * 400 : deltaY;
  const k = pinch ? 0.01 : 0.002;
  return Math.exp(-Math.max(-200, Math.min(200, px)) * k);
}

/** Viewer top bar hides after this long without mouse movement or key press. */
export const AUTO_HIDE_MS = 2500;

/** Whether the overlay chrome is shown; `pinned` (menu/dialog open, pointer on the bar) wins. */
export function chromeVisible(lastActivityMs: number, nowMs: number, pinned: boolean): boolean {
  return pinned || nowMs - lastActivityMs < AUTO_HIDE_MS;
}
