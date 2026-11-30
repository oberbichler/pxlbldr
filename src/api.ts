// Typed wrappers around the Tauri commands, events and custom protocols.
import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  DeviceInfo, ExportSummary, Library, MediaDetails, Progress, TemplatePreview, TemplateSample, TrashProgress, TrashReport,
} from "./types";

// All command errors are German strings (rejected promise value).

export const listDevices = () => invoke<DeviceInfo[]>("list_devices");

export const loadLibrary = (serial: string) => invoke<Library>("load_library", { serial });

/** Resolves with the export id right away; progress/result arrive as events. */
export const startExport = (serial: string, entryIds: number[], parentDir: string, template: string) =>
  invoke<string>("start_export", { serial, entryIds, parentDir, template });

/** Renders an export template for a few entries (pure; never touches the phone). */
export const templatePreview = (template: string, samples: TemplateSample[]) =>
  invoke<TemplatePreview>("template_preview", { template, samples });

export const cancelExport = (exportId: string) => invoke<void>("cancel_export", { exportId });

/** Moves the verified items of a finished export to the Android trash (once per export). */
export const trashExport = (exportId: string) => invoke<TrashReport>("trash_export", { exportId });

/** Moves entries to the Android trash WITHOUT export verification (UI must warn first). */
export const trashEntries = (serial: string, entryIds: number[]) =>
  invoke<TrashReport>("trash_entries", { serial, entryIds });

/** Stops a running trash before its next item (no-op when none runs). */
export const cancelTrash = () => invoke<void>("cancel_trash");

export const onTrashProgress = (cb: (p: TrashProgress) => void): Promise<UnlistenFn> =>
  listen<TrashProgress>("trash-progress", (e) => cb(e.payload));

/** Runs `run` while forwarding `trash-progress` events to `cb` (listening starts first). */
export async function withTrashProgress<T>(cb: (p: TrashProgress) => void, run: () => Promise<T>): Promise<T> {
  const unlisten = await onTrashProgress(cb);
  try {
    return await run();
  } finally {
    unlisten();
  }
}

export const setAdbPath = (path: string | null) => invoke<void>("set_adb_path", { path });

/** Local path of the cached original (for videos, use `convertFileSrc`). */
export const originalPath = (serial: string, id: number) =>
  invoke<string>("original_path", { serial, id });

/** EXIF capture details (read-only; empty for videos / files without EXIF). */
export const mediaDetails = (serial: string, id: number) =>
  invoke<MediaDetails>("media_details", { serial, id });

/** `asset://` URL of the video inside a motion photo (extracted from the cached original). */
export const motionVideoUrl = async (serial: string, id: number) =>
  convertFileSrc(await invoke<string>("motion_video_path", { serial, id }));

/** `asset://` URL of the cached original, for `<video src>`. */
export const originalFileUrl = async (serial: string, id: number) =>
  convertFileSrc(await originalPath(serial, id));

export const onExportProgress = (cb: (p: Progress) => void): Promise<UnlistenFn> =>
  listen<Progress>("export-progress", (e) => cb(e.payload));

export const onExportDone = (cb: (s: ExportSummary) => void): Promise<UnlistenFn> =>
  listen<ExportSummary>("export-done", (e) => cb(e.payload));

const isWindows = typeof navigator !== "undefined" && navigator.userAgent.includes("Windows");

function protocolUrl(scheme: string, serial: string, id: number, v?: number): string {
  const base = isWindows ? `http://${scheme}.localhost` : `${scheme}://localhost`;
  const query = v === undefined ? "" : `?v=${v}`;
  return `${base}/${encodeURIComponent(serial)}/${id}${query}`;
}

/** Thumbnail URL; `v` (use `entry.sortMs`) is a cache-buster. */
export const thumbUrl = (serial: string, id: number, v?: number) =>
  protocolUrl("thumb", serial, id, v);

/** Full-resolution image URL (images only; videos via `originalFileUrl`). */
export const originalUrl = (serial: string, id: number, v?: number) =>
  protocolUrl("original", serial, id, v);
