import { describe, expect, it } from "vitest";
import type { Entry, ExportSummary } from "../types";
import {
  baseName, classifyTrashed, deviceMessage, errorText, exportSummaryLine, formatBytes, formatCount,
  groupFailures, libraryLine, notExportedWarning, pickSerial, progressLine, selectionLine, skippedItems,
  trashEntriesQuestion, trashExportQuestion, trashResultLine,
} from "./format";

function e(id: number, members: number[] = [id], name = `p${id}.jpg`): Entry {
  return {
    id, members, name, relDir: "DCIM/Camera/", mime: "image/jpeg", kind: "photo", motion: false, raw: false,
    day: "2026-11-28", sortMs: 0, totalSize: 1, width: 1, height: 1, orientation: 1, durationMs: null,
  };
}

function summary(over: Partial<ExportSummary> = {}): ExportSummary {
  return {
    exportId: "x", exportDir: "/tmp/x", verifiedEntryIds: [], failed: [], cancelled: false,
    connectionLost: false, manifestFinalized: true, ...over,
  };
}

describe("numbers", () => {
  it("formats counts with German grouping", () => {
    expect(formatCount(12431)).toBe("12.431");
  });
  it("formats bytes in decimal units", () => {
    expect(formatBytes(512)).toBe("512 B");
    expect(formatBytes(12_000)).toBe("12 KB");
    expect(formatBytes(3_400_000)).toBe("3,4 MB");
    expect(formatBytes(412_000_000)).toBe("412 MB");
    expect(formatBytes(48_200_000_000)).toBe("48,2 GB");
    expect(formatBytes(999_700_000)).toBe("1,0 GB");
  });
  it("library and selection lines", () => {
    expect(libraryLine(12431, 48_200_000_000)).toBe("12.431 Elemente · 48,2 GB");
    expect(libraryLine(1, 1000)).toBe("1 Element · 1,0 KB");
    expect(selectionLine(37, 412_000_000)).toBe("37 ausgewählt (412 MB)");
    expect(selectionLine(0, 0)).toBe("Nichts ausgewählt");
  });
});

describe("export and trash texts", () => {
  it("summary line", () => {
    expect(exportSummaryLine(summary({ verifiedEntryIds: Array(412).fill(1), failed: Array(3).fill({ name: "a", reason: "b" }) })))
      .toBe("412 kopiert und geprüft, 3 fehlgeschlagen");
    expect(exportSummaryLine(summary({ verifiedEntryIds: [1, 2] }))).toBe("2 kopiert und geprüft");
    expect(exportSummaryLine(summary({ cancelled: true }))).toBe("0 kopiert und geprüft, abgebrochen");
  });
  it("trash export question uses the brief's copy", () => {
    expect(trashExportQuestion(412)).toBe(
      "412 geprüfte Elemente in den Papierkorb des Handys verschieben? Sie sind dort 30 Tage wiederherstellbar. Ein Google-Fotos-Backup ist davon nicht betroffen.",
    );
    expect(trashExportQuestion(1)).toBe(
      "1 geprüftes Element in den Papierkorb des Handys verschieben? Es ist dort 30 Tage wiederherstellbar. Ein Google-Fotos-Backup ist davon nicht betroffen.",
    );
  });
  it("plain trash question and warning", () => {
    expect(trashEntriesQuestion(37, 412_000_000)).toMatch(/^37 Elemente \(412 MB\) in den Papierkorb/);
    expect(notExportedWarning(5)).toBe("5 Elemente wurden in dieser Sitzung nicht kopiert und geprüft.");
    expect(notExportedWarning(1)).toBe("1 Element wurde in dieser Sitzung nicht kopiert und geprüft.");
    expect(notExportedWarning(1200)).toBe("1.200 Elemente wurden in dieser Sitzung nicht kopiert und geprüft.");
    expect(trashResultLine(3)).toBe("3 in den Papierkorb verschoben");
  });
  it("groups identical failure reasons", () => {
    const lost = "Verbindung zum Handy verloren";
    const failed = [
      ...Array.from({ length: 2000 }, (_, i) => ({ name: `f${i}.jpg`, reason: lost })),
      { name: "x.jpg", reason: "Prüfsumme stimmt nicht überein" },
    ];
    expect(groupFailures(failed)).toEqual([
      { reason: lost, count: 2000, names: ["f0.jpg", "f1.jpg", "f2.jpg"] },
      { reason: "Prüfsumme stimmt nicht überein", count: 1, names: ["x.jpg"] },
    ]);
    expect(groupFailures([])).toEqual([]);
  });
  it("progress line", () => {
    expect(progressLine(12, 1400)).toBe("12 / 1.400");
  });
  it("counts an entry as moved only when all members were trashed", () => {
    const pair = e(1, [1, 2]);
    const half = e(5, [5, 6]);
    const entries = [pair, e(3), e(4), half];
    const r = classifyTrashed(entries, [1, 2, 4, 5]);
    expect(r.moved).toBe(2);
    expect(r.partial).toEqual([half]);
    expect(classifyTrashed(entries, [])).toEqual({ moved: 0, partial: [] });
  });
  it("names skipped items by entry or member id", () => {
    const entries = [e(1, [1, 2], "a.jpg"), e(3, [3], "b.jpg")];
    expect(skippedItems(entries, { trashed: [], skipped: [[2, "x"], [3, "y"], [9, "z"]], cancelled: false })).toEqual([
      { name: "a.jpg", reason: "x" }, { name: "b.jpg", reason: "y" }, { name: "#9", reason: "z" },
    ]);
  });
});

describe("misc", () => {
  it("baseName", () => {
    expect(baseName("/sdcard/DCIM/Camera/PXL_1.jpg")).toBe("PXL_1.jpg");
    expect(baseName("")).toBe("");
  });
  it("errorText", () => {
    expect(errorText("adb fehlt")).toBe("adb fehlt");
    expect(errorText(new Error("kaputt"))).toBe("kaputt");
    expect(errorText(42)).toBe("Unbekannter Fehler");
  });
  it("pickSerial keeps current, else prefers ready device", () => {
    const devs = [
      { serial: "a", state: "unauthorized", model: null },
      { serial: "b", state: "device", model: "Pixel_9" },
    ];
    expect(pickSerial(devs, "a")).toBe("a");
    expect(pickSerial(devs, "gone")).toBe("b");
    expect(pickSerial([devs[0]], null)).toBe("a");
    expect(pickSerial([], "a")).toBeNull();
  });
  it("deviceMessage", () => {
    expect(deviceMessage(undefined)).toMatch(/^Kein Gerät verbunden/);
    expect(deviceMessage({ serial: "a", state: "unauthorized", model: null })).toBe("Bitte USB-Debugging auf dem Handy erlauben");
    expect(deviceMessage({ serial: "a", state: "device", model: null })).toBeNull();
  });
});
