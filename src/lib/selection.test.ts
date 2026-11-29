import { describe, expect, it } from "vitest";
import { applyClick, deviceChanged, toggleDay } from "./selection";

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
  it("plain click replaces selection and sets anchor", () => {
    const sel = new Set([1, 2]);
    const r = applyClick(sel, order, 1, 4, none);
    expect([...r.sel]).toEqual([4]);
    expect(r.anchor).toBe(4);
    expect([...sel]).toEqual([1, 2]);
  });
  it("meta toggles and moves anchor", () => {
    const sel = new Set([1]);
    const r = applyClick(sel, order, 1, 3, { shift: false, meta: true });
    expect([...r.sel].sort()).toEqual([1, 3]);
    expect(r.anchor).toBe(3);
    const r2 = applyClick(r.sel, order, 3, 3, { shift: false, meta: true });
    expect([...r2.sel]).toEqual([1]);
    expect([...r.sel].sort()).toEqual([1, 3]);
  });
  it("shift selects inclusive range, either direction, keeps anchor", () => {
    const r = applyClick(new Set([6]), order, 2, 4, { shift: true, meta: false });
    expect([...r.sel]).toEqual([2, 3, 4]);
    expect(r.anchor).toBe(2);
    const r2 = applyClick(new Set(), order, 5, 3, { shift: true, meta: false });
    expect([...r2.sel].sort()).toEqual([3, 4, 5]);
  });
  it("shift+meta adds range to selection", () => {
    const r = applyClick(new Set([6]), order, 2, 4, { shift: true, meta: true });
    expect([...r.sel].sort()).toEqual([2, 3, 4, 6]);
  });
  it("shift without anchor acts as plain click", () => {
    const r = applyClick(new Set([1]), order, null, 3, { shift: true, meta: false });
    expect([...r.sel]).toEqual([3]);
    expect(r.anchor).toBe(3);
  });
  it("shift with anchor missing from order acts as plain click", () => {
    const r = applyClick(new Set([1]), order, 99, 3, { shift: true, meta: false });
    expect([...r.sel]).toEqual([3]);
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
