import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";
import type { Entry, Library } from "./types";
import { loadLibrary, setAdbPath } from "./api";
import { filterEntries } from "./lib/layout";
import { loadPrefs, savePrefs } from "./lib/prefs";
import { applyClick, deviceChanged, toggleDay } from "./lib/selection";
import { pruneSelection } from "./lib/grid";
import { addExported, exportedFor, type ExportedBySerial } from "./lib/exported";
import { deviceMessage, errorText, pickSerial } from "./lib/format";
import { DeviceBar, useDevices } from "./components/DeviceBar";
import { Grid, type ClickMods } from "./components/Grid";
import { Viewer } from "./components/Viewer";
import { Sidebar } from "./components/Sidebar";
import { ExportFlow, type ExportMode } from "./components/ExportFlow";
import { TrashFlow } from "./components/TrashFlow";

type Flow =
  | { kind: "export"; mode: ExportMode; serial: string; entries: Entry[] }
  | { kind: "trash"; serial: string; entries: Entry[] };

const EMPTY: Entry[] = [];

const NON_TEXT_INPUTS = ["checkbox", "radio", "range", "button", "submit"];

/** Text entry fields keep Cmd+A / Esc for themselves. */
function isTextEntry(t: EventTarget | null): boolean {
  if (!(t instanceof HTMLElement)) return false;
  if (t instanceof HTMLInputElement) return !NON_TEXT_INPUTS.includes(t.type);
  return t.isContentEditable || t.tagName === "TEXTAREA";
}

/** Controls that react to Space themselves. */
function isControl(t: EventTarget | null): boolean {
  return t instanceof HTMLElement && ["INPUT", "SELECT", "TEXTAREA", "BUTTON"].includes(t.tagName);
}

export default function App() {
  const { devices, error: deviceError } = useDevices();
  const [chosenSerial, setChosenSerial] = useState<string | null>(null);
  const serial = pickSerial(devices, chosenSerial);
  const device = devices.find((d) => d.serial === serial);
  const readySerial = device?.state === "device" ? device.serial : null;

  const [library, setLibrary] = useState<Library | null>(null);
  const [loading, setLoading] = useState(false);
  const [reloadKey, setReloadKey] = useState(0);
  const [error, setError] = useState<string | null>(null);

  const [prefs, setPrefs] = useState(loadPrefs);
  useEffect(() => savePrefs(prefs), [prefs]);
  const disabledSources = useMemo(() => new Set(prefs.disabledSources), [prefs.disabledSources]);
  const [zoom, setZoom] = useState(160);

  const [selected, setSelected] = useState<Set<number>>(() => new Set());
  const [anchor, setAnchor] = useState<number | null>(null);
  const [exportedBySerial, setExportedBySerial] = useState<ExportedBySerial>(() => new Map());
  const exported = exportedFor(exportedBySerial, readySerial);
  /** Export folder per `serial` → entry id (last verified export in this session). */
  const [exportDirs, setExportDirs] = useState<ReadonlyMap<string, ReadonlyMap<number, string>>>(() => new Map());
  const [viewerId, setViewerId] = useState<number | null>(null);
  const [flow, setFlow] = useState<Flow | null>(null);

  // Library load on device change / reload; stale responses are ignored.
  const loadSeq = useRef(0);
  const loadedSerial = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    const seq = ++loadSeq.current;
    setViewerId(null);
    if (deviceChanged(loadedSerial.current, readySerial)) {
      // Ids are per phone: never carry a selection (or the old grid) over to another phone.
      setSelected(new Set());
      setAnchor(null);
      setLibrary(null);
    }
    loadedSerial.current = readySerial;
    if (!readySerial) {
      setLibrary(null);
      setLoading(false);
      return;
    }
    setLoading(true);
    loadLibrary(readySerial).then(
      (lib) => {
        if (seq !== loadSeq.current) return;
        setLibrary(lib);
        setLoading(false);
      },
      (e) => {
        if (seq !== loadSeq.current) return;
        setLoading(false);
        setError(errorText(e));
      },
    );
  }, [readySerial, reloadKey]);

  const entries = library?.entries ?? EMPTY;
  const byId = useMemo(() => new Map(entries.map((e) => [e.id, e])), [entries]);
  const visible = useMemo(
    () => filterEntries(entries, { photos: prefs.photos, videos: prefs.videos, disabledSources }),
    [entries, prefs.photos, prefs.videos, disabledSources],
  );
  const order = useMemo(() => visible.map((e) => e.id), [visible]);

  // Selection only ever covers visible entries (actions must not hit hidden items).
  useEffect(() => {
    const ids = new Set(order);
    setSelected((s) => pruneSelection(s, ids));
  }, [order]);

  const selectedEntries = useMemo(() => visible.filter((e) => selected.has(e.id)), [visible, selected]);
  const selectedSize = useMemo(() => selectedEntries.reduce((n, e) => n + e.totalSize, 0), [selectedEntries]);

  // Stable callbacks for memoized tiles; read current state through a ref.
  const live = useRef({ selected, anchor, order, viewerId, flow, selectedEntries });
  live.current = { selected, anchor, order, viewerId, flow, selectedEntries };

  const onTileClick = useCallback((id: number, mods: ClickMods) => {
    const { selected, order, anchor } = live.current;
    const r = applyClick(selected, order, anchor, id, mods);
    setSelected(r.sel);
    setAnchor(r.anchor);
  }, []);
  const onOpen = useCallback((id: number) => {
    setAnchor(id);
    setViewerId(id);
  }, []);
  const onToggleDay = useCallback((ids: number[]) => {
    setSelected((s) => toggleDay(s, ids));
  }, []);

  const step = useCallback((delta: number) => {
    const { order, viewerId } = live.current;
    if (viewerId === null || order.length === 0) return;
    const i = order.indexOf(viewerId);
    const next = order[Math.min(order.length - 1, Math.max(0, (i === -1 ? 0 : i) + delta))];
    setViewerId(next);
    setAnchor(next);
  }, []);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      const { flow, viewerId, selected, anchor, order } = live.current;
      if (flow) return; // dialogs handle their own keys
      if (viewerId !== null) {
        if (ev.key === "Escape" || ev.key === " ") setViewerId(null);
        else if (ev.key === "ArrowLeft") step(-1);
        else if (ev.key === "ArrowRight") step(1);
        else return;
        ev.preventDefault();
        return;
      }
      if (isTextEntry(ev.target)) return;
      if (ev.key === "a" && (ev.metaKey || ev.ctrlKey)) {
        ev.preventDefault();
        setSelected(new Set(order));
      } else if (ev.key === "Escape") {
        setSelected(new Set());
        setAnchor(null);
      } else if (ev.key === " " && !isControl(ev.target)) {
        ev.preventDefault();
        const target = anchor !== null && selected.has(anchor) ? anchor : order.find((id) => selected.has(id));
        if (target !== undefined) setViewerId(target);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [step]);

  const startFlow = (kind: "copy" | "take" | "trash") => {
    const { selectedEntries } = live.current;
    if (!readySerial || selectedEntries.length === 0 || flow) return;
    setViewerId(null);
    setFlow(kind === "trash"
      ? { kind: "trash", serial: readySerial, entries: selectedEntries }
      : { kind: "export", mode: kind, serial: readySerial, entries: selectedEntries });
  };

  const closeFlow = useCallback((trashed: boolean) => {
    setFlow(null);
    if (trashed) {
      setSelected(new Set());
      setReloadKey((k) => k + 1);
    }
  }, []);

  const onExported = useCallback((serial: string, ids: number[], exportDir: string) => {
    setExportedBySerial((prev) => addExported(prev, serial, ids));
    if (ids.length === 0) return;
    setExportDirs((prev) => {
      const dirs = new Map(prev.get(serial) ?? []);
      ids.forEach((id) => dirs.set(id, exportDir));
      return new Map(prev).set(serial, dirs);
    });
  }, []);

  const pickAdb = async () => {
    try {
      const path = await open({ directory: false, multiple: false, title: "adb-Programm auswählen" });
      if (typeof path === "string") await setAdbPath(path);
    } catch (e) {
      setError(errorText(e));
    }
  };

  const viewerEntry = viewerId !== null ? byId.get(viewerId) : undefined;
  const status = deviceError ?? deviceMessage(device);

  return (
    <div className="app">
      <DeviceBar
        devices={devices} serial={serial} onSerial={setChosenSerial}
        library={library} loading={loading}
        sidebarOpen={prefs.sidebarOpen} onToggleSidebar={() => setPrefs((p) => ({ ...p, sidebarOpen: !p.sidebarOpen }))}
        zoom={zoom} onZoom={setZoom}
        selectedCount={selectedEntries.length} selectedSize={selectedSize}
        busy={flow !== null || !readySerial || loading} flowOpen={flow !== null}
        onCopy={() => startFlow("copy")} onTake={() => startFlow("take")} onTrash={() => startFlow("trash")}
        onReload={() => setReloadKey((k) => k + 1)}
        onClearSelection={() => { setSelected(new Set()); setAnchor(null); }}
      />
      {error && (
        <div className="banner" role="alert">
          <span>{error}</span>
          <button onClick={() => setError(null)} aria-label="Meldung schließen">×</button>
        </div>
      )}
      {status ? (
        <div className="status">
          <p>{status}</p>
          {deviceError && <button onClick={pickAdb}>adb auswählen …</button>}
        </div>
      ) : !library ? (
        <div className="status"><p className="muted">{loading ? "Lade Mediathek …" : ""}</p></div>
      ) : (
        <div className="main">
          {prefs.sidebarOpen && (
            <Sidebar
              entries={entries} visibleCount={visible.length}
              photos={prefs.photos} videos={prefs.videos} disabledSources={disabledSources}
              onPhotos={(photos) => setPrefs((p) => ({ ...p, photos }))}
              onVideos={(videos) => setPrefs((p) => ({ ...p, videos }))}
              onDisabledSources={(off) => setPrefs((p) => ({ ...p, disabledSources: [...off].sort() }))}
            />
          )}
          <Grid
            serial={readySerial ?? ""}
            entries={visible} byId={byId} zoom={zoom}
            selected={selected} exported={exported}
            onTileClick={onTileClick} onOpen={onOpen} onToggleDay={onToggleDay}
          />
        </div>
      )}
      {viewerEntry && readySerial && (
        <Viewer
          serial={readySerial} entry={viewerEntry}
          exported={exported.has(viewerEntry.id)} exportDir={exportDirs.get(readySerial)?.get(viewerEntry.id)}
          position={`${order.indexOf(viewerEntry.id) + 1} / ${order.length}`}
          onPrev={() => step(-1)} onNext={() => step(1)} onClose={() => setViewerId(null)}
        />
      )}
      {flow?.kind === "export" && (
        <ExportFlow
          mode={flow.mode} serial={flow.serial} entries={flow.entries}
          onExported={(ids, dir) => onExported(flow.serial, ids, dir)} onError={setError} onClose={closeFlow}
        />
      )}
      {flow?.kind === "trash" && (
        <TrashFlow
          serial={flow.serial} entries={flow.entries} exported={exportedFor(exportedBySerial, flow.serial)}
          onError={setError} onClose={closeFlow}
        />
      )}
    </div>
  );
}
