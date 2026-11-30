import { describe, expect, it } from "vitest";
import { DEFAULT_PREFS, clampSidebarWidth, parsePrefs } from "./prefs";

describe("parsePrefs", () => {
  it("defaults to everything on", () => {
    expect(parsePrefs(null)).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("not json")).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("42")).toEqual(DEFAULT_PREFS);
  });
  it("round-trips and drops bad fields", () => {
    const p = {
      photos: false, videos: true, disabledSources: ["Kamera"], disabledYears: ["2024"], sidebarOpen: false,
      sidebarWidth: 312,
    };
    expect(parsePrefs(JSON.stringify(p))).toEqual(p);
    expect(parsePrefs('{"photos":"no","disabledSources":["A",3]}')).toEqual({ ...DEFAULT_PREFS, disabledSources: ["A"] });
    expect(parsePrefs('{"disabledYears":["2023","x",2022,"20255"]}').disabledYears).toEqual(["2023"]);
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
