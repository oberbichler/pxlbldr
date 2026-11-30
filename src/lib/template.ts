// Export layout template (`%Y/%Y-%m-%d/%N`): stored choice, presets, token insertion, samples.
// Rendering and validation live in Rust (`export/template.rs`) so preview and export agree.
import type { Entry, TemplateSample } from "../types";
import { sourceGroup } from "./sources";

/** Same as `DEFAULT_TEMPLATE` in Rust: the layout pxlbldr always used. */
export const DEFAULT_TEMPLATE = "%Y/%Y-%m-%d/%N";

export interface Preset {
  label: string;
  template: string;
}

export const PRESETS: Preset[] = [
  { label: "Jahr / Tag", template: DEFAULT_TEMPLATE },
  { label: "Jahr / Monat", template: "%Y/%Y-%m %B/%N" },
  { label: "Nach Quelle", template: "%Q/%Y/%N" },
  { label: "Flach, Zeitstempel", template: "%Y-%m-%d %H.%M.%S" },
];

const KEY = "pxlbldr.exportTemplate";

export function loadTemplate(): string {
  try {
    const v = localStorage.getItem(KEY);
    return v && v.trim() ? v : DEFAULT_TEMPLATE;
  } catch {
    return DEFAULT_TEMPLATE;
  }
}

export function saveTemplate(t: string): void {
  try {
    if (t === DEFAULT_TEMPLATE) localStorage.removeItem(KEY);
    else localStorage.setItem(KEY, t);
  } catch {
    // Storage unavailable: the template is only kept for this session.
  }
}

/** Inserts `%<token>` over the selection `[start, end)`; returns the new value and caret. */
export function insertToken(value: string, start: number, end: number, token: string): { value: string; caret: number } {
  const a = Math.max(0, Math.min(start, value.length));
  const z = Math.max(a, Math.min(end, value.length));
  const ins = `%${token}`;
  return { value: value.slice(0, a) + ins + value.slice(z), caret: a + ins.length };
}

/** Template split for display: literal text, placeholders and folder separators. */
export type Part = { kind: "text" | "token" | "sep"; text: string };

export function templateParts(t: string): Part[] {
  const parts: Part[] = [];
  const push = (kind: Part["kind"], text: string) => {
    const last = parts[parts.length - 1];
    if (kind === "text" && last?.kind === "text") last.text += text;
    else parts.push({ kind, text });
  };
  for (let i = 0; i < t.length; i++) {
    const c = t[i];
    if (c === "%" && i + 1 < t.length) {
      push(t[i + 1] === "%" ? "text" : "token", t.slice(i, i + 2));
      i++;
    } else push(c === "/" ? "sep" : "text", c);
  }
  return parts;
}

/** Up to `n` preview samples: the selection if any, else entries from different sources. */
export function pickSamples(selected: Entry[], all: Entry[], n = 3): TemplateSample[] {
  let chosen: Entry[];
  if (selected.length > 0) chosen = selected.slice(0, n);
  else {
    const seen = new Set<string>();
    chosen = [];
    for (const e of all) {
      const g = sourceGroup(e.relDir);
      if (seen.has(g)) continue;
      seen.add(g);
      chosen.push(e);
      if (chosen.length === n) break;
    }
  }
  return chosen.map((e) => ({ name: e.name, relDir: e.relDir, mime: e.mime, sortMs: e.sortMs }));
}
