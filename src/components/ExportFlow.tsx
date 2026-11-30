import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { Entry, ExportSummary, Progress, TrashProgress, TrashReport } from "../types";
import {
  cancelExport, cancelTrash, onExportDone, onExportProgress, startExport, trashExport, withTrashProgress,
} from "../api";
import {
  STORAGE_HINT, errorText, exportSummaryLine, formatCount, groupFailures, trashExportQuestion,
} from "../lib/format";
import { ConfirmDialog } from "./ConfirmDialog";
import { ProgressPanel } from "./ProgressPanel";
import { loadTemplate } from "../lib/template";
import { TrashResult } from "./TrashResult";

export type ExportMode = "copy" | "take";

const LAST_DIR_KEY = "pxlbldr.lastExportDir";

function loadLastDir(): string | undefined {
  try {
    return localStorage.getItem(LAST_DIR_KEY) ?? undefined;
  } catch {
    return undefined;
  }
}

function saveLastDir(dir: string) {
  try {
    localStorage.setItem(LAST_DIR_KEY, dir);
  } catch {
    // storage unavailable: only the folder suggestion is lost
  }
}

type Step =
  | { kind: "picking" }
  | { kind: "running" }
  | { kind: "summary"; summary: ExportSummary }
  | { kind: "confirm"; summary: ExportSummary; error?: string }
  | { kind: "trashing"; summary: ExportSummary }
  | { kind: "trashed"; report: TrashReport };

interface Props {
  mode: ExportMode;
  serial: string;
  entries: Entry[];
  /** Verified entry ids of a finished export (for the "exportiert" badge). */
  onExported: (verifiedEntryIds: number[], exportDir: string) => void;
  onError: (message: string) => void;
  /** Flow finished; `trashed` = the phone library changed and must be reloaded. */
  onClose: (trashed: boolean) => void;
  /** False while only the (non-modal) progress card is shown. */
  onModal: (modal: boolean) => void;
}

/** Kopieren / Übernehmen: pick folder → export → summary → (Übernehmen) confirm → trash. */
export function ExportFlow({ mode, serial, entries, onExported, onError, onClose, onModal }: Props) {
  const [step, setStep] = useState<Step>({ kind: "picking" });
  const [progress, setProgress] = useState<Progress | null>(null);
  const [cancelling, setCancelling] = useState(false);
  const [trashProgress, setTrashProgress] = useState<TrashProgress | null>(null);
  const [trashAborting, setTrashAborting] = useState(false);
  const exportIdRef = useRef<string | null>(null);
  useEffect(() => {
    onModal(step.kind !== "running");
    return () => onModal(true);
  }, [step.kind, onModal]);
  const trashInFlight = useRef(false); // synchronous guard: trashExport at most once
  const started = useRef(false);

  // Props captured once: the flow is mounted per run.
  const ctx = useRef({ serial, entries, onExported, onError, onClose });

  useEffect(() => {
    if (started.current) return; // StrictMode double-mount guard: never start two exports
    started.current = true;
    const { serial, entries, onExported, onError, onClose } = ctx.current;
    const unlisten: (() => void)[] = [];
    let earlyDone: ExportSummary[] = [];

    // Listeners live until the done event (the flow is never unmounted while an export runs).
    const handleDone = (s: ExportSummary) => {
      unlisten.forEach((u) => u());
      onExported(s.verifiedEntryIds, s.exportDir);
      setStep({ kind: "summary", summary: s });
    };

    (async () => {
      const last = loadLastDir();
      let dir: string | null;
      try {
        const picked = await open({ directory: true, defaultPath: last, title: "Zielordner für den Export wählen" });
        dir = typeof picked === "string" ? picked : null;
      } catch (e) {
        onError(errorText(e));
        onClose(false);
        return;
      }
      if (!dir) {
        onClose(false);
        return;
      }
      saveLastDir(dir);
      try {
        // Listen before starting so no event can be missed.
        unlisten.push(await onExportProgress(setProgress));
        unlisten.push(
          await onExportDone((s) => {
            if (exportIdRef.current === null) earlyDone.push(s);
            else if (s.exportId === exportIdRef.current) handleDone(s);
          }),
        );
        setStep({ kind: "running" });
        const id = await startExport(serial, entries.map((e) => e.id), dir, loadTemplate());
        exportIdRef.current = id;
        const early = earlyDone.find((s) => s.exportId === id);
        earlyDone = [];
        if (early) handleDone(early);
      } catch (e) {
        unlisten.forEach((u) => u());
        onError(errorText(e));
        onClose(false);
      }
    })();
  }, []);

  const cancel = useCallback(async () => {
    const id = exportIdRef.current;
    if (!id) return;
    setCancelling(true);
    try {
      await cancelExport(id);
    } catch (e) {
      // The export may have just finished; the done event still arrives.
      ctx.current.onError(errorText(e));
    }
  }, []);

  const doTrash = async (summary: ExportSummary) => {
    if (trashInFlight.current) return;
    trashInFlight.current = true;
    setTrashProgress(null);
    setTrashAborting(false);
    setStep({ kind: "trashing", summary });
    try {
      const report = await withTrashProgress(setTrashProgress, () => trashExport(summary.exportId));
      setStep({ kind: "trashed", report });
    } catch (e) {
      // The backend fails only before touching the phone and keeps the export for a retry
      // (e.g. phone unplugged): stay in the confirm dialog.
      trashInFlight.current = false;
      setStep({ kind: "confirm", summary, error: errorText(e) });
    }
  };

  const abortTrash = () => {
    setTrashAborting(true);
    cancelTrash().catch((e) => onError(errorText(e)));
  };

  switch (step.kind) {
    case "picking":
      return null;
    case "running":
      return <ProgressPanel progress={progress} cancelling={cancelling} onCancel={cancel} />;
    case "summary":
      return (
        <ExportSummaryPanel
          summary={step.summary}
          canTrash={mode === "take" && !step.summary.cancelled && step.summary.verifiedEntryIds.length > 0}
          offerTrash={mode === "take"}
          onReveal={async () => {
            try {
              await revealItemInDir(step.summary.exportDir);
            } catch (e) {
              onError(errorText(e));
            }
          }}
          onTrash={() => setStep({ kind: "confirm", summary: step.summary })}
          onClose={() => onClose(false)}
        />
      );
    case "confirm":
    case "trashing":
      return (
        <ConfirmDialog
          title="Vom Handy löschen"
          confirmLabel="In den Papierkorb verschieben"
          busy={step.kind === "trashing"}
          error={step.kind === "confirm" ? step.error : null}
          progress={trashProgress}
          onAbort={abortTrash}
          aborting={trashAborting}
          onConfirm={() => doTrash(step.summary)}
          onCancel={() => onClose(false)}
        >
          <p>{trashExportQuestion(step.summary.verifiedEntryIds.length)}</p>
          <p className="muted">{STORAGE_HINT}</p>
        </ConfirmDialog>
      );
    case "trashed":
      return (
        <TrashResult
          report={step.report}
          entries={entries}
          retryHint="Nicht verschobene Bilder bleiben auf dem Handy. Für einen neuen Versuch bitte erneut übernehmen."
          onClose={() => onClose(true)}
        />
      );
  }
}

interface SummaryProps {
  summary: ExportSummary;
  offerTrash: boolean;
  canTrash: boolean;
  onReveal: () => void;
  onTrash: () => void;
  onClose: () => void;
}

function ExportSummaryPanel({ summary, offerTrash, canTrash, onReveal, onTrash, onClose }: SummaryProps) {
  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label="Export abgeschlossen">
      <div className="dialog">
        <h2>{summary.cancelled ? "Export abgebrochen" : summary.connectionLost ? "Export unterbrochen" : "Export abgeschlossen"}</h2>
        <p>{exportSummaryLine(summary)}</p>
        {summary.connectionLost && (
          <p className="warning">
            Die Verbindung zum Handy ist abgerissen – der Export wurde beendet. Bitte Handy anschließen und die
            fehlenden Elemente erneut exportieren.
          </p>
        )}
        <p className="path" title={summary.exportDir}>{summary.exportDir}</p>
        {!summary.manifestFinalized && (
          <p className="warning">Protokolldatei konnte nicht abgeschlossen werden.</p>
        )}
        {summary.failed.length > 0 && (
          <ul className="item-list">
            {groupFailures(summary.failed).map((g) => (
              <li key={g.reason}>
                {g.count === 1
                  ? <><strong>{g.names[0]}</strong> – {g.reason}</>
                  : <><strong>{formatCount(g.count)}×</strong> {g.reason}
                    <span className="muted"> (z. B. {g.names.join(", ")})</span></>}
              </li>
            ))}
          </ul>
        )}
        {offerTrash && !canTrash && (
          <p>{summary.cancelled
            ? "Der Export wurde abgebrochen – es wird nichts vom Handy gelöscht."
            : "Keine geprüften Dateien – es wird nichts vom Handy gelöscht."}</p>
        )}
        <div className="dialog-actions">
          <button onClick={onReveal}>Im Finder zeigen</button>
          <button className={canTrash ? "" : "primary"} autoFocus={!canTrash} onClick={onClose}>
            {canTrash ? "Nichts löschen" : "Schließen"}
          </button>
          {canTrash && <button className="danger" onClick={onTrash}>Weiter zum Löschen …</button>}
        </div>
      </div>
    </div>
  );
}
