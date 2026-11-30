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
  /** MIME type of the primary member. */
  mime: string;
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
  /** Video duration in ms (MediaStore); `null` for images or when unknown. */
  durationMs: number | null;
}

export interface Library {
  entries: Entry[];
  /** Number of entries (a RAW pair counts once). */
  totalCount: number;
  /** Sum of all file sizes in bytes. */
  totalSize: number;
  /** How the phone was reached (adb server socket or adb CLI fallback). */
  transport: "adb-server" | "usb" | "adb-cli";
  /** Phone user-data partition; `null` when it could not be read. */
  storage: { totalBytes: number; freeBytes: number } | null;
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

/** EXIF capture details (`media_details`); all fields optional. */
export interface MediaDetails {
  make: string | null;
  model: string | null;
  lens: string | null;
  fNumber: number | null;
  /** Seconds. */
  exposureS: number | null;
  iso: number | null;
  focalMm: number | null;
  focal35mm: number | null;
  /** Signed decimal degrees (south / west negative). */
  lat: number | null;
  lon: number | null;
  /** Metres; negative below sea level. */
  altM: number | null;
  /** `YYYY-MM-DDTHH:MM:SS`, camera local time. */
  takenLocal: string | null;
  /** e.g. `+01:00`. */
  offset: string | null;
}

/** A library entry as preview input for an export template. */
export interface TemplateSample {
  name: string;
  relDir: string;
  mime: string;
  sortMs: number;
}

export interface TokenExample {
  /** Placeholder letter, written as `%<token>`. */
  token: string;
  label: string;
  hint: string | null;
  group: "date" | "file";
  /** Value for the first sample. */
  example: string;
}

/** `template_preview`: rendered paths or the template error, plus all placeholders. */
export interface TemplatePreview {
  error: string | null;
  paths: string[];
  tokens: TokenExample[];
  defaultTemplate: string;
}
