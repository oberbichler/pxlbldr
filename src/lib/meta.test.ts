import { describe, expect, it } from "vitest";
import {
  cameraName, formatAltitude, formatAperture, formatDuration, formatExifDateTime, formatExposure, formatFocal,
  formatGps, formatResolution, infoHeader, mapsUrl,
} from "./meta";

describe("metadata formatting", () => {
  it("resolution with megapixels", () => {
    expect(formatResolution(4080, 3072)).toBe("4080 × 3072 (12,5 MP)");
    expect(formatResolution(0, 3072)).toBeNull();
  });
  it("duration m:ss", () => {
    expect(formatDuration(3797)).toBe("0:04");
    expect(formatDuration(15056)).toBe("0:15");
    expect(formatDuration(725_000)).toBe("12:05");
    expect(formatDuration(3_723_000)).toBe("1:02:03");
  });
  it("aperture", () => {
    expect(formatAperture(1.68)).toBe("ƒ/1,7");
    expect(formatAperture(2)).toBe("ƒ/2");
  });
  it("exposure", () => {
    expect(formatExposure(1 / 120)).toBe("1/120 s");
    expect(formatExposure(0.008333)).toBe("1/120 s");
    expect(formatExposure(0.065737)).toBe("1/15 s");
    expect(formatExposure(1.5)).toBe("1,5 s");
    expect(formatExposure(2)).toBe("2 s");
  });
  it("focal length", () => {
    expect(formatFocal(6.9, 24)).toBe("6,9 mm (24 mm KB)");
    expect(formatFocal(2.74, null)).toBe("2,7 mm");
  });
  it("gps decimal with German hemispheres", () => {
    expect(formatGps(48.13722, 11.57556)).toBe("48,1372° N, 11,5756° O");
    expect(formatGps(-33.8568, -151.2153)).toBe("33,8568° S, 151,2153° W");
    expect(formatAltitude(594)).toBe("594 m über NN");
    expect(formatAltitude(-12.4)).toBe("12 m unter NN");
  });
  it("maps url", () => {
    expect(mapsUrl(48.1, 11.5, "PXL 1.jpg")).toBe("https://maps.apple.com/?ll=48.100000,11.500000&q=PXL%201.jpg");
  });
  it("camera name", () => {
    expect(cameraName("Google", "Pixel 8")).toBe("Google Pixel 8");
    expect(cameraName("samsung", "Samsung SM-G991B")).toBe("Samsung SM-G991B");
    expect(cameraName(null, "Pixel 8")).toBe("Pixel 8");
    expect(cameraName(null, null)).toBeNull();
  });
  it("exif date time is shown in camera local time", () => {
    expect(formatExifDateTime("2025-01-25T22:23:05", "+01:00")).toBe("Samstag, 25. Januar 2025 um 22:23:05 (UTC+01:00)");
    expect(formatExifDateTime("2025-01-25T22:23:05", null)).toBe("Samstag, 25. Januar 2025 um 22:23:05");
    expect(formatExifDateTime("garbage", null)).toBeNull();
  });
});

describe("infoHeader", () => {
  it("uses the EXIF local time with offset", () => {
    expect(infoHeader(0, "2025-01-25T22:23:05", "+01:00")).toEqual({ date: "Sa., 25. Jan. 2025", time: "22:23 · UTC+01:00" });
    expect(infoHeader(0, "2025-01-25T22:23:05", null).time).toBe("22:23");
  });
  it("falls back to the library timestamp for missing or bad EXIF times", () => {
    const fallback = infoHeader(Date.UTC(2024, 5, 1, 12), null, null);
    expect(fallback.date).toMatch(/2024/);
    expect(infoHeader(Date.UTC(2024, 5, 1, 12), "garbage", "+01:00")).toEqual(fallback);
  });
});
