import { useRef, useState } from "react";
import type { Entry, TrashProgress, TrashReport } from "../types";
import { cancelTrash, trashEntries, withTrashProgress } from "../api";
import { STORAGE_HINT, errorText, notExportedWarning, trashEntriesQuestion } from "../lib/format";
import { ConfirmDialog } from "./ConfirmDialog";
import { TrashResult } from "./TrashResult";

interface Props {
  serial: string;
  entries: Entry[];
  /** Entry ids verified by an export in this session. */
  exported: ReadonlySet<number>;
  onError: (message: string) => void;
  /** `trashed` = the phone library may have changed and must be reloaded. */
  onClose: (trashed: boolean) => void;
}

/** "In den Papierkorb" without export: confirm (with warning) → trashEntries → result. */
export function TrashFlow({ serial, entries, exported, onError, onClose }: Props) {
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<TrashProgress | null>(null);
  const [aborting, setAborting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [report, setReport] = useState<TrashReport | null>(null);
  const inFlight = useRef(false); // synchronous guard against double confirm

  if (report) {
    return (
      <TrashResult
        report={report}
        entries={entries}
        retryHint="Nicht verschobene Bilder bleiben auf dem Handy."
        onClose={() => onClose(true)}
      />
    );
  }

  const size = entries.reduce((sum, e) => sum + e.totalSize, 0);
  const notExported = entries.filter((e) => !exported.has(e.id)).length;
  const confirm = async () => {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError(null);
    setProgress(null);
    setAborting(false);
    try {
      setReport(await withTrashProgress(setProgress, () => trashEntries(serial, entries.map((e) => e.id))));
    } catch (e) {
      // The backend fails only before touching the phone: keep the dialog open for a retry.
      setError(errorText(e));
      setBusy(false);
      inFlight.current = false;
    }
  };
  const abort = () => {
    setAborting(true);
    cancelTrash().catch((e) => onError(errorText(e)));
  };

  return (
    <ConfirmDialog
      title="In den Papierkorb"
      confirmLabel="In den Papierkorb verschieben"
      warning={notExported > 0 ? notExportedWarning(notExported) : null}
      error={error}
      busy={busy}
      progress={progress}
      onAbort={abort}
      aborting={aborting}
      onConfirm={confirm}
      onCancel={() => onClose(false)}
    >
      <p>{trashEntriesQuestion(entries.length, size)}</p>
      <p className="muted">{STORAGE_HINT}</p>
    </ConfirmDialog>
  );
}
