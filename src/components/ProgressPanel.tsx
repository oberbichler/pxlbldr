import type { Progress } from "../types";
import { baseName, formatBytes, formatCount } from "../lib/format";

interface Props {
  progress: Progress | null;
  cancelling: boolean;
  onCancel: () => void;
}

/** Export progress as a card in the bottom-right corner (not modal): files, data, current
 * file, cancel. The grid stays usable meanwhile; actions stay locked until the export ends. */
export function ProgressPanel({ progress, cancelling, onCancel }: Props) {
  const p = progress;
  const pct = p && p.bytesTotal > 0 ? Math.min(100, (p.bytesDone / p.bytesTotal) * 100) : 0;
  return (
    <div className="task-card" role="status" aria-label="Kopieren">
      <div className="task-head">
        <b>Kopieren und prüfen …</b>
        <button onClick={onCancel} disabled={cancelling}>{cancelling ? "Wird abgebrochen …" : "Abbrechen"}</button>
      </div>
      <progress max={100} value={pct} />
      <div className="task-line">
        <span>{p ? `${formatCount(p.done)} von ${formatCount(p.total)} Dateien` : "Wird vorbereitet …"}</span>
        <span>{p ? `${formatBytes(p.bytesDone)} / ${formatBytes(p.bytesTotal)}` : ""}</span>
      </div>
      <div className="task-file ellipsis" title={p?.current}>{p?.current ? baseName(p.current) : "\u00a0"}</div>
    </div>
  );
}
