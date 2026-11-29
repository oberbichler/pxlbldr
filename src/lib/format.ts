// Pure German text/number helpers for the UI.
import type { DeviceInfo, Entry, ExportSummary, FailedItem, TrashReport } from "../types";

const intFmt = new Intl.NumberFormat("de-DE", { maximumFractionDigits: 0 });
const oneDecFmt = new Intl.NumberFormat("de-DE", { minimumFractionDigits: 1, maximumFractionDigits: 1 });
const dateTimeFmt = new Intl.DateTimeFormat("de-DE", {
  weekday: "short", day: "numeric", month: "long", year: "numeric", hour: "2-digit", minute: "2-digit",
});

/** `12.431` */
export function formatCount(n: number): string {
  return intFmt.format(n);
}

/** Decimal units like macOS Finder: `48,2 GB`, `412 MB`, `3,4 MB`, `12 KB`, `512 B`. */
export function formatBytes(bytes: number): string {
  if (bytes < 1000) return `${intFmt.format(bytes)} B`;
  const units = ["KB", "MB", "GB", "TB"];
  let v = bytes;
  let u = -1;
  while (v >= 1000 && u < units.length - 1) {
    v /= 1000;
    u++;
  }
  // Round first so 999,96 MB does not print as "1.000 MB".
  if (units[u] !== "TB" && Number(v.toFixed(units[u] === "GB" ? 1 : 0)) >= 1000) {
    v /= 1000;
    u++;
  }
  const fmt = units[u] === "GB" || units[u] === "TB" || v < 10 ? oneDecFmt : intFmt;
  return `${fmt.format(v)} ${units[u]}`;
}

/** `12.431 Elemente · 48,2 GB` */
export function libraryLine(count: number, size: number): string {
  return `${formatCount(count)} ${count === 1 ? "Element" : "Elemente"} · ${formatBytes(size)}`;
}

/** `37 ausgewählt (412 MB)` */
export function selectionLine(count: number, size: number): string {
  if (count === 0) return "Nichts ausgewählt";
  return `${formatCount(count)} ausgewählt (${formatBytes(size)})`;
}

export function formatDateTime(ms: number): string {
  return dateTimeFmt.format(new Date(ms));
}

/** `412 kopiert und geprüft, 3 fehlgeschlagen` (+ `, abgebrochen`). */
export function exportSummaryLine(s: ExportSummary): string {
  let text = `${formatCount(s.verifiedEntryIds.length)} kopiert und geprüft`;
  if (s.failed.length > 0) text += `, ${formatCount(s.failed.length)} fehlgeschlagen`;
  if (s.cancelled) text += ", abgebrochen";
  return text;
}

/** `n` counts entries (a RAW pair is one element). */
export function trashExportQuestion(n: number): string {
  const head = n === 1
    ? "1 geprüftes Element in den Papierkorb des Handys verschieben? Es ist dort 30 Tage wiederherstellbar."
    : `${formatCount(n)} geprüfte Elemente in den Papierkorb des Handys verschieben? Sie sind dort 30 Tage wiederherstellbar.`;
  return `${head} Ein Google-Fotos-Backup ist davon nicht betroffen.`;
}

export function trashEntriesQuestion(n: number, size: number): string {
  const head = n === 1
    ? `1 Element (${formatBytes(size)}) in den Papierkorb des Handys verschieben? Es ist dort 30 Tage wiederherstellbar.`
    : `${formatCount(n)} Elemente (${formatBytes(size)}) in den Papierkorb des Handys verschieben? Sie sind dort 30 Tage wiederherstellbar.`;
  return `${head} Ein Google-Fotos-Backup ist davon nicht betroffen.`;
}

/** Shown in both trash confirm dialogs. */
export const STORAGE_HINT =
  "Der Speicher auf dem Handy wird erst nach 30 Tagen frei – oder sobald der Papierkorb in Google Fotos geleert wird.";

/** Red warning for a plain trash of entries not exported in this session. */
export function notExportedWarning(n: number): string {
  return n === 1
    ? "1 Element wurde in dieser Sitzung nicht kopiert und geprüft."
    : `${formatCount(n)} Elemente wurden in dieser Sitzung nicht kopiert und geprüft.`;
}

/** Failures grouped by identical reason (first-seen order), so thousands of identical
 * failures show as one line `N× reason`. */
export function groupFailures(failed: FailedItem[]): { reason: string; count: number; names: string[] }[] {
  const groups = new Map<string, { reason: string; count: number; names: string[] }>();
  for (const f of failed) {
    let g = groups.get(f.reason);
    if (!g) {
      g = { reason: f.reason, count: 0, names: [] };
      groups.set(f.reason, g);
    }
    g.count++;
    if (g.names.length < 3) g.names.push(f.name);
  }
  return [...groups.values()];
}

/** `12 / 400` */
export function progressLine(done: number, total: number): string {
  return `${formatCount(done)} / ${formatCount(total)}`;
}

export function trashResultLine(n: number): string {
  return `${formatCount(n)} in den Papierkorb verschoben`;
}

/** Splits requested entries by trash outcome: moved = all members trashed, partial = some. */
export function classifyTrashed(entries: Entry[], trashedMemberIds: number[]): { moved: number; partial: Entry[] } {
  const trashed = new Set(trashedMemberIds);
  let moved = 0;
  const partial: Entry[] = [];
  for (const e of entries) {
    const n = e.members.filter((m) => trashed.has(m)).length;
    if (n === e.members.length && n > 0) moved++;
    else if (n > 0) partial.push(e);
  }
  return { moved, partial };
}

/** Resolves skip ids (entry id or member id) to a display name. */
export function skippedItems(entries: Entry[], report: TrashReport): { name: string; reason: string }[] {
  const byId = new Map<number, string>();
  for (const e of entries) {
    for (const m of e.members) if (!byId.has(m)) byId.set(m, e.name);
    byId.set(e.id, e.name);
  }
  return report.skipped.map(([id, reason]) => ({ name: byId.get(id) ?? `#${id}`, reason }));
}

/** Last path segment of a remote or local path. */
export function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? path;
}

/** Invoke rejections are German strings; anything else gets a generic fallback. */
export function errorText(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error && e.message) return e.message;
  return "Unbekannter Fehler";
}

/** Keep the current serial while it is connected, else prefer a ready device. */
export function pickSerial(devices: DeviceInfo[], current: string | null): string | null {
  if (current && devices.some((d) => d.serial === current)) return current;
  return (devices.find((d) => d.state === "device") ?? devices[0])?.serial ?? null;
}

/** Status hint for the selected device; null when it is usable. */
export function deviceMessage(device: DeviceInfo | undefined): string | null {
  if (!device) return "Kein Gerät verbunden – Pixel per USB anschließen und USB-Debugging aktivieren";
  if (device.state === "device") return null;
  if (device.state === "unauthorized") return "Bitte USB-Debugging auf dem Handy erlauben";
  if (device.state === "offline") return "Gerät ist offline – USB-Kabel trennen und neu verbinden";
  return `Gerät nicht bereit (${device.state})`;
}

export function deviceLabel(d: DeviceInfo): string {
  return d.model ? d.model.replace(/_/g, " ") : d.serial;
}
