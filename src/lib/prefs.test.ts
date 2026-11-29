import { describe, expect, it } from "vitest";
import { DEFAULT_PREFS, parsePrefs } from "./prefs";

describe("parsePrefs", () => {
  it("defaults to everything on", () => {
    expect(parsePrefs(null)).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("not json")).toEqual(DEFAULT_PREFS);
    expect(parsePrefs("42")).toEqual(DEFAULT_PREFS);
  });
  it("round-trips and drops bad fields", () => {
    const p = { photos: false, videos: true, disabledSources: ["Kamera"], sidebarOpen: false };
    expect(parsePrefs(JSON.stringify(p))).toEqual(p);
    expect(parsePrefs('{"photos":"no","disabledSources":["A",3]}')).toEqual({ ...DEFAULT_PREFS, disabledSources: ["A"] });
  });
});
