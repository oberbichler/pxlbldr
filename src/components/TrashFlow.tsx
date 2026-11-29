import { useRef, useState } from "react";
import type { Entry, TrashReport } from "../types";
import { trashEntries } from "../api";
import { errorText, notExportedWarning, trashEntriesQuestion } from "../lib/format";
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
    try {
      setReport(await trashEntries(serial, entries.map((e) => e.id)));
    } catch (e) {
      onError(errorText(e));
      onClose(true);
    }
  };

  return (
    <ConfirmDialog
      title="In den Papierkorb"
      confirmLabel="In den Papierkorb verschieben"
      warning={notExported > 0 ? notExportedWarning(notExported) : null}
      busy={busy}
      onConfirm={confirm}
      onCancel={() => onClose(false)}
    >
      <p>{trashEntriesQuestion(entries.length, size)}</p>
    </ConfirmDialog>
  );
}
