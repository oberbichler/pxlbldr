import { describe, expect, it } from "vitest";
import { applyClick, checkState, deviceChanged, tileClickAction, toggleDay } from "./selection";

describe("deviceChanged", () => {
  it("drops the selection when the phone changes, is unplugged or first loads", () => {
    expect(deviceChanged("A", "B")).toBe(true);
    expect(deviceChanged("A", null)).toBe(true);
    expect(deviceChanged(null, "B")).toBe(true);
    expect(deviceChanged(undefined, "A")).toBe(true);
  });
  it("keeps the selection on a reload of the same phone", () => {
    expect(deviceChanged("A", "A")).toBe(false);
    expect(deviceChanged(null, null)).toBe(false);
  });
});

const order = [1, 2, 3, 4, 5, 6];
const none = { shift: false, meta: false };

describe("applyClick", () => {
  it("plain click toggles one item on and off, keeping the rest", () => {
    const sel = new Set([1, 2]);
    const r = applyClick(sel, order, 1, 4, none);
    expect([...r.sel].sort()).toEqual([1, 2, 4]);
    expect(r.anchor).toBe(4);
    const r2 = applyClick(r.sel, order, 4, 4, none);
    expect([...r2.sel].sort()).toEqual([1, 2]);
    expect([...sel]).toEqual([1, 2]);
  });
  it("meta click behaves like plain click (toggle)", () => {
    const r = applyClick(new Set([1]), order, 1, 3, { shift: false, meta: true });
    expect([...r.sel].sort()).toEqual([1, 3]);
    const r2 = applyClick(r.sel, order, 3, 3, { shift: false, meta: true });
    expect([...r2.sel]).toEqual([1]);
  });
  it("shift adds the inclusive range to the selection, either direction, keeps anchor", () => {
    const r = applyClick(new Set([6]), order, 2, 4, { shift: true, meta: false });
    expect([...r.sel].sort()).toEqual([2, 3, 4, 6]);
    expect(r.anchor).toBe(2);
    const r2 = applyClick(new Set(), order, 5, 3, { shift: true, meta: false });
    expect([...r2.sel].sort()).toEqual([3, 4, 5]);
  });
  it("shift without usable anchor toggles like a plain click", () => {
    expect([...applyClick(new Set([1]), order, null, 3, { shift: true, meta: false }).sel].sort()).toEqual([1, 3]);
    expect([...applyClick(new Set([1]), order, 99, 3, { shift: true, meta: false }).sel].sort()).toEqual([1, 3]);
  });
});

describe("checkState", () => {
  it("reports none, some or all", () => {
    expect(checkState(new Set(), [1, 2])).toBe("off");
    expect(checkState(new Set([1]), [1, 2])).toBe("partial");
    expect(checkState(new Set([1, 2, 9]), [1, 2])).toBe("on");
    expect(checkState(new Set([1]), [])).toBe("off");
  });
});

describe("toggleDay", () => {
  it("selects all when not all selected", () => {
    const sel = new Set([1]);
    expect([...toggleDay(sel, [1, 2, 3])].sort()).toEqual([1, 2, 3]);
    expect([...sel]).toEqual([1]);
  });
  it("deselects all when all selected", () => {
    expect([...toggleDay(new Set([1, 2, 3, 9]), [1, 2, 3])]).toEqual([9]);
  });
});

describe("tileClickAction", () => {
  it("corner check toggles, Shift on the check adds a range", () => {
    expect(tileClickAction(true, none)).toBe("toggle");
    expect(tileClickAction(true, { shift: false, meta: true })).toBe("toggle");
    expect(tileClickAction(true, { shift: true, meta: false })).toBe("range");
  });
  it("tile body opens; Cmd/Ctrl toggles, Shift adds a range", () => {
    expect(tileClickAction(false, none)).toBe("open");
    expect(tileClickAction(false, { shift: false, meta: true })).toBe("toggle");
    expect(tileClickAction(false, { shift: true, meta: false })).toBe("range");
  });
});
