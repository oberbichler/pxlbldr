export function applyClick(
  sel: Set<number>,
  order: number[],
  anchor: number | null,
  id: number,
  mods: { shift: boolean; meta: boolean },
): { sel: Set<number>; anchor: number } {
  if (mods.shift && anchor !== null) {
    const a = order.indexOf(anchor);
    const b = order.indexOf(id);
    if (a !== -1 && b !== -1) {
      const range = order.slice(Math.min(a, b), Math.max(a, b) + 1);
      const next = mods.meta ? new Set(sel) : new Set<number>();
      for (const r of range) next.add(r);
      return { sel: next, anchor };
    }
  }
  if (mods.meta) {
    const next = new Set(sel);
    if (!next.delete(id)) next.add(id);
    return { sel: next, anchor: id };
  }
  return { sel: new Set([id]), anchor: id };
}

export function toggleDay(sel: Set<number>, dayIds: number[]): Set<number> {
  const next = new Set(sel);
  const all = dayIds.length > 0 && dayIds.every((i) => sel.has(i));
  for (const i of dayIds) {
    if (all) next.delete(i);
    else next.add(i);
  }
  return next;
}
