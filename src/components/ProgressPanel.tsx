import type { Progress } from "../types";
import { baseName, formatBytes, formatCount } from "../lib/format";

interface Props {
  progress: Progress | null;
  cancelling: boolean;
  onCancel: () => void;
}

/** Export progress: files, MB, current file, cancel. */
export function ProgressPanel({ progress, cancelling, onCancel }: Props) {
  const p = progress;
  const pct = p && p.bytesTotal > 0 ? Math.min(100, (p.bytesDone / p.bytesTotal) * 100) : 0;
  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label="Kopieren">
      <div className="dialog">
        <h2>Kopieren und prüfen …</h2>
        <progress max={100} value={pct} />
        <dl className="progress-stats">
          <dt>Dateien</dt>
          <dd>{p ? `${formatCount(p.done)} / ${formatCount(p.total)}` : "–"}</dd>
          <dt>Daten</dt>
          <dd>{p ? `${formatBytes(p.bytesDone)} / ${formatBytes(p.bytesTotal)}` : "–"}</dd>
          <dt>Aktuelle Datei</dt>
          <dd className="ellipsis" title={p?.current}>{p?.current ? baseName(p.current) : "–"}</dd>
        </dl>
        <div className="dialog-actions">
          <button onClick={onCancel} disabled={cancelling}>
            {cancelling ? "Wird abgebrochen …" : "Abbrechen"}
          </button>
        </div>
      </div>
    </div>
  );
}
