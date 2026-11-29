// DTOs mirrored from the Rust side (serde camelCase).

/** adb device state; any other adb state string is passed through as-is. */
export type DeviceState = "device" | "unauthorized" | "offline" | (string & {});

export interface DeviceInfo {
  serial: string;
  state: DeviceState;
  model: string | null;
}

export type MediaKind = "photo" | "video" | "screenshot";

export interface Entry {
  /** Primary member id. */
  id: number;
  /** Member ids, primary first (RAW pair: JPG cover + DNG). */
  members: number[];
  name: string;
  relDir: string;
  kind: MediaKind;
  motion: boolean;
  raw: boolean;
  /** Local day, `YYYY-MM-DD`. */
  day: string;
  sortMs: number;
  totalSize: number;
  width: number;
  height: number;
  orientation: number;
}

export interface Library {
  entries: Entry[];
  /** Number of entries (a RAW pair counts once). */
  totalCount: number;
  /** Sum of all file sizes in bytes. */
  totalSize: number;
}

export interface Progress {
  done: number;
  total: number;
  bytesDone: number;
  bytesTotal: number;
  /** Remote path of the file processed last. */
  current: string;
}

export interface FailedItem {
  name: string;
  reason: string;
}

export interface ExportSummary {
  exportId: string;
  exportDir: string;
  /** Entries all of whose members were verified. */
  verifiedEntryIds: number[];
  failed: FailedItem[];
  cancelled: boolean;
  /** The run stopped early because the phone was no longer reachable. */
  connectionLost: boolean;
  manifestFinalized: boolean;
}

export interface TrashReport {
  /** Member ids moved to the trash (confirmed). */
  trashed: number[];
  /** `[id, reason]`: entry-level skips keyed by entry id, trash failures by member id. */
  skipped: [number, string][];
  /** Stopped by the user; untouched items are not listed. */
  cancelled: boolean;
}

/** `trash-progress` payload; counts files (a RAW pair counts twice). */
export interface TrashProgress {
  done: number;
  total: number;
}
