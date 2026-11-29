/**
 * Photo-library selection model (like Google Fotos): a toggle flips one item without touching
 * the rest; Shift adds the range from the anchor to the clicked item. Cmd/Ctrl behave like
 * a plain toggle so muscle memory from Finder still works.
 */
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
      const next = new Set(sel);
      for (const r of order.slice(Math.min(a, b), Math.max(a, b) + 1)) next.add(r);
      return { sel: next, anchor };
    }
  }
  const next = new Set(sel);
  if (!next.delete(id)) next.add(id);
  return { sel: next, anchor: id };
}

export type CheckState = "off" | "partial" | "on";

/** Selection state of a group (e.g. a day) for its round check control. */
export function checkState(sel: ReadonlySet<number>, ids: number[]): CheckState {
  const n = ids.reduce((c, i) => c + (sel.has(i) ? 1 : 0), 0);
  return n === 0 ? "off" : n === ids.length ? "on" : "partial";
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

/** True when the library is (re)loaded for a different phone (or none) than before. MediaStore
 * ids are only unique per phone, so then selection, anchor and the old library must be dropped
 * before anything else happens — a stale selection could otherwise hit unpicked photos on the
 * new phone. A reload of the same phone keeps the selection. */
export function deviceChanged(prevSerial: string | null | undefined, nextSerial: string | null): boolean {
  return prevSerial !== nextSerial;
}

export type TileAction = "toggle" | "range" | "open";

/** What a click on a grid tile does: the corner check selects (Shift = range), the tile body
 * opens the detail view unless Cmd/Ctrl (toggle) or Shift (range) is held. */
export function tileClickAction(onCheck: boolean, mods: { shift: boolean; meta: boolean }): TileAction {
  if (mods.shift) return "range";
  if (onCheck || mods.meta) return "toggle";
  return "open";
}
