import { useEffect, useRef, type ReactNode } from "react";
import type { TrashProgress } from "../types";
import { progressLine } from "../lib/format";

interface Props {
  title: string;
  children: ReactNode;
  /** Shown in red below the message. */
  warning?: string | null;
  /** Error of the last attempt (shown in red; the dialog stays open for a retry). */
  error?: string | null;
  confirmLabel: string;
  cancelLabel?: string;
  busy?: boolean;
  /** Progress while busy (`x / y`). */
  progress?: TrashProgress | null;
  /** While busy: stops the running action (the cancel button turns into "Abbrechen"). */
  onAbort?: () => void;
  /** An abort was requested and is pending. */
  aborting?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}

/** Modal confirmation for destructive actions; Esc cancels, the cancel button has focus. */
export function ConfirmDialog({
  title, children, warning, error, confirmLabel, cancelLabel = "Abbrechen", busy = false, progress, onAbort,
  aborting = false, onConfirm, onCancel,
}: Props) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  useEffect(() => cancelRef.current?.focus(), []);
  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape" && !busy) {
        ev.preventDefault();
        onCancel();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  // While busy the left button aborts the running action, once it has reported progress
  // (only then the backend has a cancel flag to set).
  const canAbort = busy && !!onAbort && !!progress && !aborting;
  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label={title}>
      <div className="dialog">
        <h2>{title}</h2>
        <div className="dialog-body">{children}</div>
        {warning && <p className="warning">{warning}</p>}
        {error && <p className="warning" role="alert">{error}</p>}
        {busy && progress && (
          <>
            <progress max={Math.max(1, progress.total)} value={progress.done} />
            <p className="muted">{progressLine(progress.done, progress.total)} Dateien</p>
          </>
        )}
        <div className="dialog-actions">
          {busy && onAbort ? (
            <button ref={cancelRef} onClick={onAbort} disabled={!canAbort}>
              {aborting ? "Wird abgebrochen …" : "Abbrechen"}
            </button>
          ) : (
            <button ref={cancelRef} onClick={onCancel} disabled={busy}>{cancelLabel}</button>
          )}
          <button className="danger" onClick={onConfirm} disabled={busy}>
            {busy ? "Bitte warten …" : confirmLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
