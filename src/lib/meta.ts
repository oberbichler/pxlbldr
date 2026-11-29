// German formatting for the viewer's metadata panel (pure).

const nf = (max: number, min = 0) =>
  new Intl.NumberFormat("de-DE", { minimumFractionDigits: min, maximumFractionDigits: max });
const int = nf(0);
const one = nf(1);
const four = nf(4, 4);

const fullFmt: Intl.DateTimeFormatOptions = {
  weekday: "long", day: "numeric", month: "long", year: "numeric",
  hour: "2-digit", minute: "2-digit", second: "2-digit",
};
const localFmt = new Intl.DateTimeFormat("de-DE", fullFmt);
const utcFmt = new Intl.DateTimeFormat("de-DE", { ...fullFmt, timeZone: "UTC" });

/** `4080 × 3072 (12,5 MP)`; null when unknown. */
export function formatResolution(w: number, h: number): string | null {
  if (!(w > 0 && h > 0)) return null;
  return `${w} × ${h} (${one.format((w * h) / 1e6)} MP)`;
}

/** `0:04`, `12:05`, `1:02:03`. */
export function formatDuration(ms: number): string {
  const total = Math.max(0, Math.round(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

/** `ƒ/1,7` */
export function formatAperture(f: number): string {
  return `ƒ/${one.format(f)}`;
}

/** `1/120 s` below one second, else `2 s` / `1,5 s`. */
export function formatExposure(s: number): string {
  if (s >= 1) return `${one.format(s)} s`;
  return `1/${int.format(Math.round(1 / s))} s`;
}

/** `6,9 mm` or `6,9 mm (24 mm KB)` with the 35 mm equivalent. */
export function formatFocal(mm: number, eq35: number | null): string {
  const base = `${one.format(mm)} mm`;
  return eq35 ? `${base} (${int.format(eq35)} mm KB)` : base;
}

/** `48,1372° N, 11,5756° O` */
export function formatGps(lat: number, lon: number): string {
  const ns = lat < 0 ? "S" : "N";
  const eo = lon < 0 ? "W" : "O";
  return `${four.format(Math.abs(lat))}° ${ns}, ${four.format(Math.abs(lon))}° ${eo}`;
}

/** `594 m über NN` / `12 m unter NN` */
export function formatAltitude(m: number): string {
  return m < 0 ? `${int.format(-m)} m unter NN` : `${int.format(m)} m über NN`;
}

/** Apple Maps link with a pin at the position, labelled `name`. */
export function mapsUrl(lat: number, lon: number, name: string): string {
  return `https://maps.apple.com/?ll=${lat.toFixed(6)},${lon.toFixed(6)}&q=${encodeURIComponent(name)}`;
}

/** `Google Pixel 8` (model already starting with the make is not repeated). */
export function cameraName(make: string | null, model: string | null): string | null {
  if (make && model) return model.toLowerCase().startsWith(make.toLowerCase()) ? model : `${make} ${model}`;
  return model ?? make;
}

/** Local timestamp in full German: `Samstag, 25. Januar 2025 um 22:23:05`. */
export function formatFullDateTime(ms: number): string {
  return localFmt.format(new Date(ms));
}

/** EXIF camera-local time (`YYYY-MM-DDTHH:MM:SS`) shown as is, plus `(UTC+01:00)` when known. */
export function formatExifDateTime(local: string, offset: string | null): string | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})$/.exec(local);
  if (!m) return null;
  const [y, mo, d, h, mi, s] = m.slice(1).map(Number);
  const date = new Date(Date.UTC(y, mo - 1, d, h, mi, s));
  if (Number.isNaN(date.getTime())) return null;
  const text = utcFmt.format(date);
  return offset && /^[+-]\d{2}:\d{2}$/.test(offset) ? `${text} (UTC${offset})` : text;
}

const headDateFmt: Intl.DateTimeFormatOptions = { weekday: "short", day: "numeric", month: "short", year: "numeric" };
const headTimeFmt: Intl.DateTimeFormatOptions = { hour: "2-digit", minute: "2-digit" };
const headDateLocal = new Intl.DateTimeFormat("de-DE", headDateFmt);
const headTimeLocal = new Intl.DateTimeFormat("de-DE", headTimeFmt);
const headDateUtc = new Intl.DateTimeFormat("de-DE", { ...headDateFmt, timeZone: "UTC" });
const headTimeUtc = new Intl.DateTimeFormat("de-DE", { ...headTimeFmt, timeZone: "UTC" });

/** Big header of the info panel: `Sa., 25. Jan. 2025` and `22:23` (+ ` · UTC+01:00`). Uses the
 * EXIF camera-local time when known, else the library timestamp in local time. */
export function infoHeader(sortMs: number, takenLocal?: string | null, offset?: string | null): { date: string; time: string } {
  const m = takenLocal ? /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})$/.exec(takenLocal) : null;
  if (m) {
    const [y, mo, d, h, mi, s] = m.slice(1).map(Number);
    const date = new Date(Date.UTC(y, mo - 1, d, h, mi, s));
    if (!Number.isNaN(date.getTime())) {
      const zone = offset && /^[+-]\d{2}:\d{2}$/.test(offset) ? ` · UTC${offset}` : "";
      return { date: headDateUtc.format(date), time: headTimeUtc.format(date) + zone };
    }
  }
  const date = new Date(sortMs);
  return { date: headDateLocal.format(date), time: headTimeLocal.format(date) };
}
