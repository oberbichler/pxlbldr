import { describe, expect, it } from "vitest";
import { DEFAULT_PREFS, clampSidebarWidth, parsePrefs } from "./prefs";

describe("parsePrefs", () => {
  it("defaults to everything on", () => {
    expect(parsePrefs(null)).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("not json")).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("42")).toEqual(DEFAULT_PREFS);
  });
  it("round-trips and drops bad fields", () => {
    const p = { media: "videos", disabledSources: ["Kamera"], year: "2024", sidebarOpen: false, sidebarWidth: 312 };
    expect(parsePrefs(JSON.stringify(p))).toEqual(p);
    expect(parsePrefs('{"media":"x","disabledSources":["A",3],"year":"20255"}')).toEqual({ ...DEFAULT_PREFS, disabledSources: ["A"] });
  });
  it("migrates the old photo/video switches", () => {
    expect(parsePrefs('{"photos":false,"videos":true}').media).toBe("videos");
    expect(parsePrefs('{"photos":true,"videos":false}').media).toBe("photos");
    expect(parsePrefs('{"photos":false,"videos":false}').media).toBe("all");
    expect(parsePrefs('{"disabledYears":["2023"]}').year).toBeNull();
  });
});

describe("sidebar width", () => {
  it("defaults to 230 and clamps stored values to 180–480", () => {
    expect(parsePrefs(null).sidebarWidth).toBe(230);
    expect(parsePrefs('{"sidebarWidth":300}').sidebarWidth).toBe(300);
    expect(parsePrefs('{"sidebarWidth":50}').sidebarWidth).toBe(180);
    expect(parsePrefs('{"sidebarWidth":9999}').sidebarWidth).toBe(480);
    expect(parsePrefs('{"sidebarWidth":"x"}').sidebarWidth).toBe(230);
  });
  it("clampSidebarWidth rounds and clamps", () => {
    expect(clampSidebarWidth(250.6)).toBe(251);
    expect(clampSidebarWidth(10)).toBe(180);
    expect(clampSidebarWidth(1000)).toBe(480);
  });
});
