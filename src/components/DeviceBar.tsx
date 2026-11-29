import { useEffect, useState } from "react";
import type { DeviceInfo, Library } from "../types";
import type { KindFilter, SourceFilter } from "../lib/layout";
import { listDevices } from "../api";
import { deviceLabel, errorText, libraryLine, selectionLine } from "../lib/format";

const POLL_MS = 2000;

/** Consecutive failed polls before the device list is treated as gone. */
const FAILURES_BEFORE_ERROR = 2;

/** Polls `listDevices` every 2 s; keeps the previous array while nothing changed. A single failed
 * poll is ignored so a transient adb hiccup does not clear the library. */
export function useDevices(): { devices: DeviceInfo[]; error: string | null } {
  const [state, setState] = useState<{ devices: DeviceInfo[]; error: string | null }>({ devices: [], error: null });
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
    poll();
    const t = setInterval(poll, POLL_MS);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);
  return state;
}

interface Props {
  devices: DeviceInfo[];
  serial: string | null;
  onSerial: (serial: string) => void;
  library: Library | null;
  loading: boolean;
  kind: KindFilter;
  onKind: (k: KindFilter) => void;
  source: SourceFilter;
  onSource: (s: SourceFilter) => void;
  zoom: number;
  onZoom: (z: number) => void;
  selectedCount: number;
  selectedSize: number;
  /** Actions disabled: a flow is open, no ready device, or the library is loading. */
  busy: boolean;
  /** An export/trash flow is open: the device picker is locked too. */
  flowOpen: boolean;
  onCopy: () => void;
  onTake: () => void;
  onTrash: () => void;
  onReload: () => void;
}

export function DeviceBar(p: Props) {
  const noSel = p.selectedCount === 0 || p.busy;
  return (
    <header className="toolbar">
      <div className="toolbar-row">
        {p.devices.length > 1 ? (
          <select
            className="device"
            value={p.serial ?? ""}
            onChange={(e) => p.onSerial(e.target.value)}
            disabled={p.flowOpen}
            aria-label="Gerät"
          >
            {p.devices.map((d) => (
              <option key={d.serial} value={d.serial}>
                {deviceLabel(d)}{d.state === "device" ? "" : ` (${d.state})`}
              </option>
            ))}
          </select>
        ) : (
          <span className="device">{p.devices[0] ? deviceLabel(p.devices[0]) : "Kein Gerät"}</span>
        )}
        <span className="muted">
          {p.loading ? "Lade Mediathek …" : p.library ? libraryLine(p.library.totalCount, p.library.totalSize) : ""}
        </span>
        <span className="spacer" />
        <select value={p.kind} onChange={(e) => p.onKind(e.target.value as KindFilter)} aria-label="Art">
          <option value="all">Alle</option>
          <option value="photo">Fotos</option>
          <option value="video">Videos</option>
          <option value="screenshot">Screenshots</option>
        </select>
        <select value={p.source} onChange={(e) => p.onSource(e.target.value as SourceFilter)} aria-label="Quelle">
          <option value="all">Alle Quellen</option>
          <option value="camera">Kamera</option>
          <option value="whatsapp">WhatsApp</option>
          <option value="screenshots">Screenshots</option>
          <option value="other">Andere</option>
        </select>
        <label className="zoom" title="Kachelgröße">
          <span aria-hidden>▫</span>
          <input
            type="range" min={96} max={256} step={8} value={p.zoom}
            onChange={(e) => p.onZoom(Number(e.target.value))}
            aria-label="Kachelgröße"
          />
          <span aria-hidden>◻</span>
        </label>
        <button onClick={p.onReload} disabled={p.busy || p.loading || !p.serial}>Neu laden</button>
      </div>
      <div className="toolbar-row">
        <span className="selection">{selectionLine(p.selectedCount, p.selectedSize)}</span>
        <span className="spacer" />
        <button onClick={p.onCopy} disabled={noSel}>Kopieren</button>
        <button className="primary" onClick={p.onTake} disabled={noSel}>Übernehmen &amp; vom Handy löschen</button>
        <button className="danger-outline" onClick={p.onTrash} disabled={noSel}>In den Papierkorb</button>
      </div>
    </header>
  );
}
