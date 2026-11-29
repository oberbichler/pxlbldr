import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";
import type { Entry, Library } from "./types";
import { loadLibrary, setAdbPath } from "./api";
import { filterEntries } from "./lib/layout";
import { loadPrefs, savePrefs } from "./lib/prefs";
import { applyClick, deviceChanged, toggleDay } from "./lib/selection";
import { isControl, isTextEntry } from "./lib/keys";
import { nextAfterRemoval } from "./lib/viewer";
import { pruneSelection } from "./lib/grid";
import { addExported, exportedFor, type ExportedBySerial } from "./lib/exported";
import { deviceMessage, errorText, pickSerial } from "./lib/format";
import { DeviceBar, useDevices } from "./components/DeviceBar";
import { Grid, type ClickMods } from "./components/Grid";
import { Viewer } from "./components/Viewer";
import { Sidebar } from "./components/Sidebar";
import { ExportFlow, type ExportMode } from "./components/ExportFlow";
import { TrashFlow } from "./components/TrashFlow";

/** `scoped`: started from the detail view for explicit entries (not the grid selection). */
type Flow =
  | { kind: "export"; mode: ExportMode; serial: string; entries: Entry[]; scoped: boolean }
  | { kind: "trash"; serial: string; entries: Entry[]; scoped: boolean };

type FlowKind = "copy" | "take" | "trash";

const EMPTY: Entry[] = [];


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
    if (deviceChanged(loadedSerial.current, readySerial)) {
      setViewerId(null);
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

  // Detail view across reloads: keep it open while its entry still exists; when it disappeared
  // (e.g. moved to the trash) show the next remaining entry, else the previous one, else close.
  const viewerOrder = useRef<number[]>([]);
  useEffect(() => {
    if (viewerId === null) return;
    const ids = new Set(order);
    if (ids.has(viewerId)) {
      viewerOrder.current = order;
    } else if (!loading) {
      setViewerId(nextAfterRemoval(viewerOrder.current, viewerId, (id) => ids.has(id)));
    }
  }, [order, viewerId, loading]);

  const selectedEntries = useMemo(() => visible.filter((e) => selected.has(e.id)), [visible, selected]);
  const selectedSize = useMemo(() => selectedEntries.reduce((n, e) => n + e.totalSize, 0), [selectedEntries]);

  // Stable callbacks for memoized tiles; read current state through a ref.
  const live = useRef({ selected, anchor, order, viewerId, flow, selectedEntries, visible });
  live.current = { selected, anchor, order, viewerId, flow, selectedEntries, visible };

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
    if (next === viewerId) return;
    setViewerId(next);
    setAnchor(next);
  }, []);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      const { flow, viewerId, selected, anchor, order } = live.current;
      if (flow) return; // dialogs handle their own keys
      if (viewerId !== null) return; // the detail view handles its own keys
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
  }, []);

  /** Starts a flow for the grid selection, or for `entryIds` (detail view; the viewer stays open). */
  const startFlow = (kind: FlowKind, entryIds?: number[]) => {
    const { selectedEntries, visible, flow } = live.current;
    const entries = entryIds ? visible.filter((e) => entryIds.includes(e.id)) : selectedEntries;
    if (!readySerial || loading || entries.length === 0 || flow) return;
    const scoped = entryIds !== undefined;
    if (!scoped) setViewerId(null);
    setFlow(kind === "trash"
      ? { kind: "trash", serial: readySerial, entries, scoped }
      : { kind: "export", mode: kind, serial: readySerial, entries, scoped });
  };

  const closeFlow = useCallback((trashed: boolean) => {
    const { flow } = live.current;
    setFlow(null);
    if (trashed) {
      if (flow?.scoped) {
        // Single item from the detail view: only drop that item, keep the grid selection.
        const ids = new Set(flow.entries.map((e) => e.id));
        setSelected((s) => new Set([...s].filter((id) => !ids.has(id))));
      } else {
        setSelected(new Set());
      }
      setReloadKey((k) => k + 1);
    }
  }, []);

  const toggleViewerSelection = useCallback(() => {
    const { selected, order, anchor, viewerId } = live.current;
    if (viewerId === null) return;
    const r = applyClick(selected, order, anchor, viewerId, { shift: false, meta: false });
    setSelected(r.sel);
    setAnchor(r.anchor);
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
          selected={selected.has(viewerEntry.id)}
          hasPrev={order.indexOf(viewerEntry.id) > 0} hasNext={order.indexOf(viewerEntry.id) < order.length - 1}
          flowOpen={flow !== null} actionsDisabled={flow !== null || loading}
          onPrev={() => step(-1)} onNext={() => step(1)} onClose={() => setViewerId(null)}
          onToggleSelect={toggleViewerSelection}
          onCopy={() => startFlow("copy", [viewerEntry.id])}
          onTake={() => startFlow("take", [viewerEntry.id])}
          onTrash={() => startFlow("trash", [viewerEntry.id])}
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
