import { Fragment, useEffect, useState, type ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { Entry, MediaDetails } from "../types";
import { mediaDetails, originalFileUrl, originalUrl } from "../api";
import { errorText, formatBytes } from "../lib/format";
import {
  cameraName, formatAltitude, formatAperture, formatDuration, formatExifDateTime, formatExposure, formatFocal,
  formatFullDateTime, formatGps, formatResolution, mapsUrl,
} from "../lib/meta";

interface Props {
  serial: string;
  entry: Entry;
  position: string;
  /** Verified by an export in this session. */
  exported: boolean;
  /** Folder of that export, when known. */
  exportDir?: string;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
}

/** Full view of one entry with metadata; keys (←/→/Esc/Space) are handled by the app. */
export function Viewer({ serial, entry, position, exported, exportDir, onPrev, onNext, onClose }: Props) {
  return (
    <div className="viewer" role="dialog" aria-modal="true" aria-label={entry.name}>
      <div className="viewer-stage">
        {entry.kind === "video"
          ? <VideoView key={entry.id} serial={serial} id={entry.id} />
          : <ImageView key={entry.id} src={originalUrl(serial, entry.id, entry.sortMs)} />}
        <button className="nav prev" onClick={onPrev} aria-label="Vorheriges">‹</button>
        <button className="nav next" onClick={onNext} aria-label="Nächstes">›</button>
      </div>
      <aside className="viewer-meta">
        <div className="viewer-head">
          <span className="muted">{position}</span>
          <button onClick={onClose} aria-label="Schließen">Schließen</button>
        </div>
        <MetaPanel serial={serial} entry={entry} exported={exported} exportDir={exportDir} />
      </aside>
    </div>
  );
}

type Row = [label: string, value: ReactNode | null | undefined];

function Section({ title, rows, children }: { title: string; rows: Row[]; children?: ReactNode }) {
  const shown = rows.filter(([, v]) => v !== null && v !== undefined && v !== "");
  if (shown.length === 0 && !children) return null;
  return (
    <section className="meta-section">
      <h3>{title}</h3>
      {shown.length > 0 && (
        <dl>
          {shown.map(([label, value]) => (
            <Fragment key={label}>
              <dt>{label}</dt>
              <dd>{value}</dd>
            </Fragment>
          ))}
        </dl>
      )}
      {children}
    </section>
  );
}

/** EXIF details per `serial:id:sortMs`, kept for the session (read once per item). */
const detailsCache = new Map<string, MediaDetails>();

/** Loads EXIF details for images (debounced so flipping through ←/→ does not queue reads). */
function useDetails(serial: string, entry: Entry): { details: MediaDetails | null; loading: boolean; error: string | null } {
  const key = `${serial}:${entry.id}:${entry.sortMs}`;
  const isImage = entry.kind !== "video";
  const [state, setState] = useState<{ key: string; details: MediaDetails | null; error: string | null }>(
    { key: "", details: null, error: null },
  );
  useEffect(() => {
    if (!isImage) return;
    const cached = detailsCache.get(key);
    if (cached) {
      setState({ key, details: cached, error: null });
      return;
    }
    let alive = true;
    const t = setTimeout(() => {
      mediaDetails(serial, entry.id).then(
        (d) => {
          detailsCache.set(key, d);
          if (alive) setState({ key, details: d, error: null });
        },
        (e) => alive && setState({ key, details: null, error: errorText(e) }),
      );
    }, 120);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [key, isImage, serial, entry.id]);
  if (!isImage) return { details: null, loading: false, error: null };
  const cached = detailsCache.get(key);
  if (cached) return { details: cached, loading: false, error: null };
  const current = state.key === key;
  return { details: current ? state.details : null, loading: !current, error: current ? state.error : null };
}

function MetaPanel({ serial, entry, exported, exportDir }: Omit<Props, "position" | "onPrev" | "onNext" | "onClose">) {
  const { details: d, loading, error } = useDetails(serial, entry);
  const yesNo = (b: boolean) => (b ? "Ja" : "Nein");
  const taken = (d?.takenLocal && formatExifDateTime(d.takenLocal, d.offset)) || formatFullDateTime(entry.sortMs);
  const hasGps = d?.lat != null && d?.lon != null;
  return (
    <div className="meta">
      <Section
        title="Datei"
        rows={[
          ["Name", entry.name],
          ["Ordner", <span className="path">{entry.relDir}</span>],
          ["Größe", formatBytes(entry.totalSize)],
          ["Typ", entry.mime],
          ["Auflösung", formatResolution(entry.width, entry.height)],
          ["Dauer", entry.kind === "video" && entry.durationMs != null ? formatDuration(entry.durationMs) : null],
        ]}
      />
      <Section
        title="Aufnahme"
        rows={[
          ["Datum & Uhrzeit", taken],
          ["Kamera", d ? cameraName(d.make, d.model) : null],
          ["Objektiv", d?.lens],
          ["Blende", d?.fNumber != null ? formatAperture(d.fNumber) : null],
          ["Belichtung", d?.exposureS != null ? formatExposure(d.exposureS) : null],
          ["ISO", d?.iso != null ? String(d.iso) : null],
          ["Brennweite", d?.focalMm != null ? formatFocal(d.focalMm, d.focal35mm) : null],
        ]}
      >
        {loading && <p className="meta-note muted">Lade Metadaten …</p>}
        {error && <p className="meta-note muted">Metadaten nicht lesbar: {error}</p>}
      </Section>
      {hasGps && (
        <Section
          title="Ort"
          rows={[
            ["Position", formatGps(d.lat!, d.lon!)],
            ["Höhe", d.altM != null ? formatAltitude(d.altM) : null],
          ]}
        >
          <button
            type="button" className="meta-button"
            onClick={() => openUrl(mapsUrl(d.lat!, d.lon!, entry.name)).catch(() => {})}
          >
            In Karten öffnen
          </button>
        </Section>
      )}
      <Section
        title="Status"
        rows={[
          ["Motion Photo", yesNo(entry.motion)],
          ["RAW-Paar", entry.raw ? `Ja (${entry.members.length} Dateien)` : "Nein"],
          ["In dieser Sitzung kopiert", yesNo(exported)],
          ["Exportordner", exported && exportDir ? <span className="path">{exportDir}</span> : null],
        ]}
      />
    </div>
  );
}

function Unavailable({ detail }: { detail?: string }) {
  return (
    <div className="viewer-msg">
      <p>Vorschau nicht verfügbar</p>
      {detail && <p className="muted">{detail}</p>}
    </div>
  );
}

function ImageView({ src }: { src: string }) {
  const [state, setState] = useState<"loading" | "ok" | "error">("loading");
  if (state === "error") return <Unavailable />;
  return (
    <>
      {state === "loading" && <div className="viewer-msg muted">Lade Original …</div>}
      <img
        className="viewer-media" src={src} alt="" draggable={false}
        style={state === "loading" ? { visibility: "hidden" } : undefined}
        onLoad={() => setState("ok")} onError={() => setState("error")}
      />
    </>
  );
}

function VideoView({ serial, id }: { serial: string; id: number }) {
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    originalFileUrl(serial, id).then(
      (u) => alive && setUrl(u),
      (e) => alive && setError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, [serial, id]);
  if (error) return <Unavailable detail={error} />;
  if (!url) return <div className="viewer-msg muted">Lade Original …</div>;
  return <video className="viewer-media" src={url} controls autoPlay onError={() => setError("Video kann nicht abgespielt werden.")} />;
}
