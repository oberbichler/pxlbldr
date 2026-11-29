import { useEffect, useState } from "react";
import type { Entry } from "../types";
import { originalFileUrl, originalUrl } from "../api";
import { errorText, formatBytes, formatDateTime } from "../lib/format";

interface Props {
  serial: string;
  entry: Entry;
  position: string;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
}

/** Full view of one entry with metadata; keys (←/→/Esc/Space) are handled by the app. */
export function Viewer({ serial, entry, position, onPrev, onNext, onClose }: Props) {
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
        <dl>
          <dt>Name</dt>
          <dd>{entry.name}</dd>
          <dt>Datum</dt>
          <dd>{formatDateTime(entry.sortMs)}</dd>
          <dt>Größe</dt>
          <dd>{formatBytes(entry.totalSize)}</dd>
          <dt>Auflösung</dt>
          <dd>{entry.width > 0 && entry.height > 0 ? `${entry.width} × ${entry.height}` : "–"}</dd>
          <dt>Pfad</dt>
          <dd className="path">{entry.relDir}{entry.name}</dd>
          {(entry.motion || entry.raw) && (
            <>
              <dt>Art</dt>
              <dd>{[entry.motion && "Motion Photo", entry.raw && "RAW + JPG"].filter(Boolean).join(", ")}</dd>
            </>
          )}
        </dl>
      </aside>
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
