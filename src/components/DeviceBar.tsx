import { useCallback, useEffect, useRef, useState, type CSSProperties } from "react";
import type { DeviceInfo, Library } from "../types";
import { listDevices } from "../api";
import { errorText, formatBytes, formatCount, libraryLine } from "../lib/format";

const POLL_MS = 2000;

/** Consecutive failed polls before the device list is treated as gone. */
const FAILURES_BEFORE_ERROR = 2;

export interface DeviceList {
  devices: DeviceInfo[];
  error: string | null;
  /** Polls right away (e.g. "Erneut prüfen", after choosing adb). */
  refresh: () => void;
}

/** Polls `listDevices` every 2 s; keeps the previous array while nothing changed. A single failed
 * poll is ignored so a transient adb hiccup does not count as a disconnect. */
export function useDevices(): DeviceList {
  const [state, setState] = useState<{ devices: DeviceInfo[]; error: string | null }>({ devices: [], error: null });
  const pollRef = useRef<() => void>(() => {});
  useEffect(() => {
    let alive = true;
    let last = "";
    let failures = 0;
    const poll = async () => {
      try {
        const devices = await listDevices();
        failures = 0;
        const key = JSON.stringify(devices);
        if (alive && key !== last) {
          last = key;
          setState({ devices, error: null });
        }
      } catch (e) {
        if (++failures < FAILURES_BEFORE_ERROR) return;
        const key = `error:${errorText(e)}`;
        if (alive && key !== last) {
          last = key;
          setState({ devices: [], error: errorText(e) });
        }
      }
    };
    pollRef.current = () => void poll();
    poll();
    const t = setInterval(poll, POLL_MS);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);
  const refresh = useCallback(() => pollRef.current(), []);
  return { ...state, refresh };
}

interface Props {
  /** Name of the phone whose library is shown. */
  deviceLabel: string;
  /** That phone is connected and ready (actions and reload need it). */
  connected: boolean;
  library: Library | null;
  loading: boolean;
  sidebarOpen: boolean;
  /** The sidebar is on screen (else the bar leaves room for the window buttons). */
  sidebarShown: boolean;
  onToggleSidebar: () => void;
  zoom: number;
  onZoom: (z: number) => void;
  selectedCount: number;
  selectedSize: number;
  /** Actions disabled: a flow is open, phone disconnected, or the library is loading. */
  busy: boolean;
  onCopy: () => void;
  onTake: () => void;
  onTrash: () => void;
  onReload: () => void;
  onSettings: () => void;
  onClearSelection: () => void;
}

/** Unified macOS toolbar above the grid. With a selection, its title and actions switch to the
 * selection in place, so nothing below moves. Free space drags the window. */
export function DeviceBar(p: Props) {
  const selecting = p.selectedCount > 0;
  const noSel = !selecting || p.busy;
  return (
    <header className={p.sidebarShown ? "toolbar" : "toolbar inset"} data-tauri-drag-region>
      <button
        type="button" className={p.sidebarOpen ? "tb-icon active" : "tb-icon"}
        onClick={p.onToggleSidebar} aria-pressed={p.sidebarOpen}
        title={p.sidebarOpen ? "Seitenleiste ausblenden" : "Seitenleiste einblenden"} aria-label="Seitenleiste"
      >
        <svg viewBox="0 0 20 20" width="18" height="18" aria-hidden="true">
          <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.4" />
          <path d="M7.5 3.5v13" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      </button>
      {selecting ? (
        <>
          <button type="button" className="tb-icon" onClick={p.onClearSelection}
            title="Auswahl aufheben (Esc)" aria-label="Auswahl aufheben">
            <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true">
              <path d="M3 3l10 10M13 3 3 13" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
            </svg>
          </button>
          <div className="tb-title" data-tauri-drag-region>
            <strong>{formatCount(p.selectedCount)} ausgewählt</strong>
            <span>{formatBytes(p.selectedSize)}</span>
          </div>
          <div className="tb-actions" role="toolbar" aria-label="Auswahl">
            <button type="button" onClick={p.onCopy} disabled={noSel} title="In einen neuen Ordner auf den Mac kopieren">Kopieren</button>
            <button type="button" className="primary" onClick={p.onTake} disabled={noSel}
              title="Auf den Mac kopieren, prüfen und danach vom Handy in den Papierkorb verschieben">
              Übernehmen &amp; löschen
            </button>
            <button type="button" className="tb-square" onClick={p.onTrash} disabled={noSel}
              title="In den Papierkorb (Entf)" aria-label="In den Papierkorb">
              <TrashIcon />
            </button>
          </div>
          <span className="tb-sep" aria-hidden="true" />
        </>
      ) : (
        <div className="tb-title" data-tauri-drag-region>
          <strong className={p.connected ? undefined : "off"}>{p.deviceLabel}</strong>
          <span>{p.loading ? "Lade Mediathek …" : p.library ? libraryLine(p.library.totalCount, p.library.totalSize) : "\u00a0"}</span>
        </div>
      )}
      <div className="zoom" title="Größe der Vorschaubilder">
        <button
          type="button" className="zoom-step" aria-label="Kleiner"
          onClick={() => p.onZoom(Math.max(96, p.zoom - 32))} disabled={p.zoom <= 96}
        >
          <svg viewBox="0 0 12 12" width="10" height="10" aria-hidden="true"><rect x="1.5" y="1.5" width="9" height="9" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.2" /></svg>
        </button>
        <input
          type="range" min={96} max={256} step={8} value={p.zoom}
          onChange={(e) => p.onZoom(Number(e.target.value))}
          aria-label="Größe der Vorschaubilder"
          style={{ "--fill": `${((p.zoom - 96) / (256 - 96)) * 100}%` } as CSSProperties}
        />
        <button
          type="button" className="zoom-step" aria-label="Größer"
          onClick={() => p.onZoom(Math.min(256, p.zoom + 32))} disabled={p.zoom >= 256}
        >
          <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true"><rect x="1.5" y="1.5" width="13" height="13" rx="2" fill="none" stroke="currentColor" strokeWidth="1.2" /></svg>
        </button>
      </div>
      <button
        type="button" className="tb-icon" onClick={p.onReload} disabled={p.busy || p.loading || !p.connected}
        title="Mediathek neu laden" aria-label="Neu laden"
      >
        <svg viewBox="0 0 16 16" width="16" height="16" aria-hidden="true">
          <path d="M13 8a5 5 0 1 1-1.5-3.55M13 2.5v3h-3" fill="none" stroke="currentColor" strokeWidth="1.4" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
      <button type="button" className="tb-icon" onClick={p.onSettings} title="Einstellungen (⌘,)" aria-label="Einstellungen">
        <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
          <path
            d="M10.3 3h3.4l.5 2.5 1.7 1 2.4-.9 1.7 2.9-1.9 1.7v2l1.9 1.7-1.7 2.9-2.4-.9-1.7 1-.5 2.5h-3.4l-.5-2.5-1.7-1-2.4.9-1.7-2.9 1.9-1.7v-2L3.5 8.5l1.7-2.9 2.4.9 1.7-1z"
            fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinejoin="round"
          />
          <circle cx="12" cy="12" r="2.8" fill="none" stroke="currentColor" strokeWidth="1.5" />
        </svg>
      </button>
    </header>
  );
}

export function TrashIcon({ size = 16 }: { size?: number }) {
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} aria-hidden="true">
      <path d="M2.5 4.5h11M6 4.5V3h4v1.5M4 4.5l.7 9h6.6l.7-9" fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}
