/** Tiles per row and the resulting (square) tile size for a container width. */
export function gridMetrics(width: number, zoom: number, gap: number): { perRow: number; tile: number } {
  const w = Math.max(0, width);
  const perRow = Math.max(1, Math.floor((w + gap) / (zoom + gap)));
  const tile = Math.max(1, Math.floor((w - gap * (perRow - 1)) / perRow));
  return { perRow, tile };
}

/** Drops selected ids that are no longer available; returns `sel` itself if unchanged. */
export function pruneSelection(sel: Set<number>, available: Set<number>): Set<number> {
  let changed = false;
  const next = new Set<number>();
  for (const id of sel) {
    if (available.has(id)) next.add(id);
    else changed = true;
  }
  return changed ? next : sel;
}
