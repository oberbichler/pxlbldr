import { describe, expect, it } from "vitest";
import { addExported, exportedFor, type ExportedBySerial } from "./exported";

describe("exported per device", () => {
  it("keeps ids separate per serial", () => {
    let m: ExportedBySerial = new Map();
    m = addExported(m, "A", [1, 2]);
    m = addExported(m, "B", [3]);
    m = addExported(m, "A", [4]);
    expect([...exportedFor(m, "A")]).toEqual([1, 2, 4]);
    expect(exportedFor(m, "B").has(1)).toBe(false);
    expect(exportedFor(m, "C").size).toBe(0);
    expect(exportedFor(m, null).size).toBe(0);
  });
  it("does not mutate and skips empty additions", () => {
    const m: ExportedBySerial = new Map([["A", new Set([1])]]);
    expect(addExported(m, "A", [])).toBe(m);
    const n = addExported(m, "A", [2]);
    expect(m.get("A")!.has(2)).toBe(false);
    expect(n.get("A")!.has(2)).toBe(true);
  });
});
