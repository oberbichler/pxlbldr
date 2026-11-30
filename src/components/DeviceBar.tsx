import { useCallback, useEffect, useRef, useState } from "react";
import type { DeviceInfo, Library } from "../types";
import { listDevices } from "../api";
import { errorText, libraryLine, selectionLine } from "../lib/format";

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

export function DeviceBar(p: Props) {
  const noSel = p.selectedCount === 0 || p.busy;
  return (
    // The window has no separate title bar: the macOS window buttons sit in this bar, and its free
    // space drags the window.
    <header className="toolbar" data-tauri-drag-region>
      <div className="toolbar-row" data-tauri-drag-region>
        <button
          type="button" className={p.sidebarOpen ? "icon-button active" : "icon-button"}
          onClick={p.onToggleSidebar} aria-pressed={p.sidebarOpen}
          title={p.sidebarOpen ? "Seitenleiste ausblenden" : "Seitenleiste einblenden"} aria-label="Seitenleiste"
        >
          <svg viewBox="0 0 20 20" width="16" height="16" aria-hidden="true">
            <rect x="2.5" y="3.5" width="15" height="13" rx="2.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
            <path d="M7.5 3.5v13" stroke="currentColor" strokeWidth="1.5" />
            <path d="M4.3 6.5h1.6M4.3 9h1.6M4.3 11.5h1.6" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" />
          </svg>
        </button>
        <span className={p.connected ? "device" : "device off"}>{p.deviceLabel}</span>
        <span className="muted">
          {p.loading ? "Lade Mediathek …" : p.library ? libraryLine(p.library.totalCount, p.library.totalSize) : ""}
        </span>
        <span className="spacer" data-tauri-drag-region />
        <div className="zoom" title="Zeilenhöhe der Übersicht">
          <button
            type="button" className="zoom-step" aria-label="Kleiner"
            onClick={() => p.onZoom(Math.max(96, p.zoom - 32))} disabled={p.zoom <= 96}
          >
            <ZoomIcon minus />
          </button>
          <input
            type="range" min={96} max={256} step={8} value={p.zoom}
            onChange={(e) => p.onZoom(Number(e.target.value))}
            aria-label="Zeilenhöhe"
          />
          <button
            type="button" className="zoom-step" aria-label="Größer"
            onClick={() => p.onZoom(Math.min(256, p.zoom + 32))} disabled={p.zoom >= 256}
          >
            <ZoomIcon />
          </button>
        </div>
        <button
          type="button" className="icon-button" onClick={p.onReload} disabled={p.busy || p.loading || !p.connected}
          title="Mediathek neu laden" aria-label="Neu laden"
        >
          <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true">
            <path d="M19 12a7 7 0 1 1-2.05-4.95M19 4.5V9h-4.5" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
        </button>
        <button type="button" className="icon-button" onClick={p.onSettings} title="Einstellungen (⌘,)" aria-label="Einstellungen">
          <svg viewBox="0 0 24 24" width="22" height="22" aria-hidden="true">
            <path
              d="M10.3 3h3.4l.5 2.5 1.7 1 2.4-.9 1.7 2.9-1.9 1.7v2l1.9 1.7-1.7 2.9-2.4-.9-1.7 1-.5 2.5h-3.4l-.5-2.5-1.7-1-2.4.9-1.7-2.9 1.9-1.7v-2L3.5 8.5l1.7-2.9 2.4.9 1.7-1z"
              fill="none" stroke="currentColor" strokeWidth="1.7" strokeLinejoin="round"
            />
            <circle cx="12" cy="12" r="2.8" fill="none" stroke="currentColor" strokeWidth="1.7" />
          </svg>
        </button>
      </div>
      {p.selectedCount > 0 && (
        // Selection bar (Google-Fotos style): only while something is selected.
        <div className="selbar" role="toolbar" aria-label="Auswahl">
          <button className="selbar-clear" onClick={p.onClearSelection} title="Auswahl aufheben (Esc)" aria-label="Auswahl aufheben">✕</button>
          <span className="selection">{selectionLine(p.selectedCount, p.selectedSize)}</span>
          <button className="selbar-text" onClick={p.onClearSelection} title="Auswahl aufheben (Esc)">Auswahl aufheben</button>
          <span className="spacer" />
          <button onClick={p.onCopy} disabled={noSel}>Kopieren</button>
          <button className="solid" onClick={p.onTake} disabled={noSel}>Übernehmen &amp; vom Handy löschen</button>
          <button onClick={p.onTrash} disabled={noSel}>In den Papierkorb</button>
        </div>
      )}
    </header>
  );
}

/** Magnifier with − or +. */
function ZoomIcon({ minus = false }: { minus?: boolean }) {
  return (
    <svg viewBox="0 0 24 24" width="20" height="20" aria-hidden="true">
      <circle cx="10.5" cy="10.5" r="6" fill="none" stroke="currentColor" strokeWidth="1.8" />
      <path d="M15 15l5 5M7.5 10.5h6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
      {!minus && <path d="M10.5 7.5v6" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />}
    </svg>
  );
}
