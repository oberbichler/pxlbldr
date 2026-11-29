import type { Entry, TrashReport } from "../types";
import { classifyTrashed, skippedItems, trashResultLine } from "../lib/format";

interface Props {
  report: TrashReport;
  /** Entries the trash was requested for (to count and name them). */
  entries: Entry[];
  /** Extra hint below the skip list, e.g. how to retry. */
  retryHint: string;
  onClose: () => void;
}

/** Result of a trash call: count moved, skipped items with reasons. */
export function TrashResult({ report, entries, retryHint, onClose }: Props) {
  const skipped = skippedItems(entries, report);
  const { moved, partial } = classifyTrashed(entries, report.trashed);
  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label="Papierkorb">
      <div className="dialog">
        <h2>Papierkorb</h2>
        <p>{trashResultLine(moved)}</p>
        {report.cancelled && (
          <p className="warning">Abgebrochen – die übrigen Elemente bleiben unverändert auf dem Handy.</p>
        )}
        {partial.length > 0 && (
          <>
            <p className="warning">Teilweise verschoben:</p>
            <ul className="item-list">
              {partial.map((e) => <li key={e.id}><strong>{e.name}</strong> – teilweise verschoben</li>)}
            </ul>
          </>
        )}
        {skipped.length > 0 && (
          <>
            <p className="warning">Nicht verschoben:</p>
            <ul className="item-list">
              {skipped.map((s, i) => (
                <li key={i}><strong>{s.name}</strong> – {s.reason}</li>
              ))}
            </ul>
          </>
        )}
        {(skipped.length > 0 || partial.length > 0) && <p>{retryHint}</p>}
        <div className="dialog-actions">
          <button className="primary" autoFocus onClick={onClose}>Schließen</button>
        </div>
      </div>
    </div>
  );
}
