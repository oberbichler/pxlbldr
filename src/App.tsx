import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import "./App.css";
import type { Entry, Library } from "./types";
import { loadLibrary, setAdbPath } from "./api";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { entryYear, filterEntries } from "./lib/layout";
import { clampSidebarWidth, loadPrefs, savePrefs } from "./lib/prefs";
import { applyClick, deviceChanged, toggleDay } from "./lib/selection";
import { isControl, isTextEntry } from "./lib/keys";
import { nextAfterRemoval } from "./lib/viewer";
import { pruneSelection } from "./lib/grid";
import { addExported, exportedFor, type ExportedBySerial } from "./lib/exported";
import { errorText } from "./lib/format";
import { deviceLabel } from "./lib/connection";
import {
  connectionView, indicator, liveSerial, loadLastSerial, saveLastSerial, type LoadedPhone,
} from "./lib/connection";
import { DeviceBar, useDevices } from "./components/DeviceBar";
import { ConnectScreen } from "./components/ConnectScreen";
import { Grid, type ClickMods } from "./components/Grid";
import { Viewer } from "./components/Viewer";
import { Sidebar } from "./components/Sidebar";
import { ResizeHandle } from "./components/ResizeHandle";
import { ExportFlow, type ExportMode } from "./components/ExportFlow";
import { TrashFlow } from "./components/TrashFlow";
import { SettingsDialog } from "./components/SettingsDialog";
import { pickSamples } from "./lib/template";

/** `scoped`: started from the detail view for explicit entries (not the grid selection). */
type Flow =
  | { kind: "export"; mode: ExportMode; serial: string; entries: Entry[]; scoped: boolean }
  | { kind: "trash"; serial: string; entries: Entry[]; scoped: boolean };

type FlowKind = "copy" | "take" | "trash";

const EMPTY: Entry[] = [];


export default function App() {
  const { devices, error: deviceError, refresh: refreshDevices } = useDevices();
  /** Picked by the user in this session (chooser, device menu, banner). */
  const [chosenSerial, setChosenSerial] = useState<string | null>(null);
  const [lastSerial] = useState(loadLastSerial);
  /** Phone the loaded `library` belongs to; kept while that phone is disconnected. */
  const [loaded, setLoaded] = useState<LoadedPhone | null>(null);
  const view = useMemo(
    () => connectionView(devices, deviceError, chosenSerial, lastSerial, loaded),
    [devices, deviceError, chosenSerial, lastSerial, loaded],
  );
  /** Ready phone to load / reload (null while disconnected: the library is kept, dimmed). */
  const target = liveSerial(view);
  const liveLabel = view.screen === "library" ? view.label : "";
  const liveLabelRef = useRef(liveLabel);
  liveLabelRef.current = liveLabel;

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
  /** Phone of the shown library. */
  const libSerial = loaded?.serial ?? null;
  /** Actions only on the loaded phone while it is connected and ready. */
  const readySerial = target !== null && libSerial === target ? target : null;
  const exported = exportedFor(exportedBySerial, libSerial);
  /** Export folder per `serial` → entry id (last verified export in this session). */
  const [exportDirs, setExportDirs] = useState<ReadonlyMap<string, ReadonlyMap<number, string>>>(() => new Map());
  const [viewerId, setViewerId] = useState<number | null>(null);
  const [flow, setFlow] = useState<Flow | null>(null);
  // A running export only shows a progress card: the grid and detail view stay usable.
  const [flowModal, setFlowModal] = useState(true);
  const modalOpen = flow !== null && flowModal;
  const [settingsOpen, setSettingsOpen] = useState(false);

  // Library load when a phone becomes live (first connect, switch, reconnect) or on reload; stale
  // responses are ignored. A disconnect keeps the library, selection and viewer as they are; the
  // same phone coming back reloads (selection kept, pruned below); another phone drops everything.
  const loadSeq = useRef(0);
  const selectionSerial = useRef<string | null | undefined>(undefined);
  useEffect(() => {
    const seq = ++loadSeq.current;
    if (!target) {
      setLoading(false);
      return;
    }
    if (deviceChanged(selectionSerial.current, target)) {
      setViewerId(null);
      // Ids are per phone: never carry a selection (or the old grid) over to another phone.
      setSelected(new Set());
      setAnchor(null);
      setLibrary(null);
      setLoaded(null);
    }
    selectionSerial.current = target;
    setLoading(true);
    loadLibrary(target).then(
      (lib) => {
        if (seq !== loadSeq.current) return;
        setLibrary(lib);
        setLoaded({ serial: target, label: liveLabelRef.current });
        saveLastSerial(target);
        setLoading(false);
      },
      (e) => {
        if (seq !== loadSeq.current) return;
        setLoading(false);
        setError(errorText(e));
      },
    );
  }, [target, reloadKey]);

  const entries = library?.entries ?? EMPTY;
  const byId = useMemo(() => new Map(entries.map((e) => [e.id, e])), [entries]);
  // A remembered year this phone has no photos from shows everything instead of nothing.
  const activeYear = useMemo(
    () => (prefs.year !== null && entries.some((e) => entryYear(e) === prefs.year) ? prefs.year : null),
    [entries, prefs.year],
  );
  const visible = useMemo(
    () => filterEntries(entries, { media: prefs.media, disabledSources, year: activeYear }),
    [entries, prefs.media, disabledSources, activeYear],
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
  // Examples in the settings: the selection, else one entry per source (stable while open).
  const templateSamples = useMemo(
    () => (settingsOpen ? pickSamples(selectedEntries, library?.entries ?? []) : []),
    [settingsOpen],
  );
  const live = useRef({ selected, anchor, order, viewerId, flow, modalOpen, selectedEntries, visible, settingsOpen });
  live.current = { selected, anchor, order, viewerId, flow, modalOpen, selectedEntries, visible, settingsOpen };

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
      const { modalOpen, viewerId, selected, anchor, order, settingsOpen } = live.current;
      if (modalOpen || settingsOpen) return; // dialogs handle their own keys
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

  // App menu (native ⌘A / ⌘, would not reach the web view): "Alles auswählen" selects all visible
  // tiles, or the text of a focused field; "Einstellungen …" opens the settings.
  useEffect(() => {
    const offs: Promise<UnlistenFn>[] = [
      listen("menu-select-all", () => {
        const { modalOpen, viewerId, settingsOpen, order } = live.current;
        if (isTextEntry(document.activeElement)) {
          document.execCommand("selectAll");
          return;
        }
        if (modalOpen || settingsOpen || viewerId !== null) return;
        setSelected(new Set(order));
      }),
      listen("menu-settings", () => {
        const { flow, viewerId } = live.current;
        if (!flow && viewerId === null) setSettingsOpen(true);
      }),
    ];
    return () => offs.forEach((p) => p.then((off) => off()));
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
      if (typeof path === "string") {
        await setAdbPath(path);
        refreshDevices();
      }
    } catch (e) {
      setError(errorText(e));
    }
  };

  const viewerEntry = viewerId !== null ? byId.get(viewerId) : undefined;
  const ind = indicator(view, devices, library?.transport);
  const switchTo = (serial: string) => {
    if (flow) return; // existing rule: no switching while an export/trash dialog is open
    setChosenSerial(serial);
  };

  // Over the detail view the banner floats on top of it (it would otherwise be hidden behind it).
  const errorBanner = error && (
    <div className={viewerId !== null ? "banner banner-float" : "banner"} role="alert">
      <span>{error}</span>
      <button onClick={() => setError(null)} aria-label="Meldung schließen">×</button>
    </div>
  );

  const settings = settingsOpen && (
    <SettingsDialog samples={templateSamples} onClose={() => setSettingsOpen(false)} />
  );

  if (view.screen !== "library") {
    return (
      <div className="app">
        {/* Integrated title bar: room for the window buttons and a drag area. */}
        <div className="titlebar-drag" data-tauri-drag-region />
        {errorBanner}
        <ConnectScreen view={view} onPick={switchTo} onPickAdb={pickAdb} onRetry={refreshDevices} />
        {settings}
      </div>
    );
  }

  const connected = view.connected;
  const showSidebar = prefs.sidebarOpen && !!library && !!libSerial;
  return (
    <div className="app">
      <div className={connected ? "main" : "main dimmed"}>
        {showSidebar && libSerial && (
          <>
            <Sidebar
              width={prefs.sidebarWidth}
              serial={libSerial} deviceName={view.label} devices={devices}
              switchLocked={flow !== null} onSwitch={switchTo} indicator={ind}
              entries={entries} visibleCount={visible.length} storage={library?.storage ?? null}
              media={prefs.media} disabledSources={disabledSources} year={activeYear}
              onMedia={(media) => setPrefs((p) => ({ ...p, media }))}
              onYear={(year) => setPrefs((p) => ({ ...p, year }))}
              onDisabledSources={(off) => setPrefs((p) => ({ ...p, disabledSources: [...off].sort() }))}
            />
            <ResizeHandle
              width={prefs.sidebarWidth}
              onWidth={(w) => setPrefs((p) => ({ ...p, sidebarWidth: clampSidebarWidth(w) }))}
            />
          </>
        )}
        <div className="content">
          <DeviceBar
            deviceLabel={view.label} connected={connected}
            library={library} loading={loading}
            sidebarOpen={prefs.sidebarOpen} sidebarShown={showSidebar}
            onToggleSidebar={() => setPrefs((p) => ({ ...p, sidebarOpen: !p.sidebarOpen }))}
            zoom={zoom} onZoom={setZoom}
            selectedCount={selectedEntries.length} selectedSize={selectedSize}
            busy={flow !== null || !readySerial || loading}
            onCopy={() => startFlow("copy")} onTake={() => startFlow("take")} onTrash={() => startFlow("trash")}
            onReload={() => setReloadKey((k) => k + 1)}
            onSettings={() => setSettingsOpen(true)}
            onClearSelection={() => { setSelected(new Set()); setAnchor(null); }}
          />
          {view.banner && (
            <div className="banner banner-warn" role="status">
              <span className="dot pulse" aria-hidden="true" />
              <span>{view.banner}</span>
              {view.others.map((d) => (
                <button key={d.serial} type="button" className="banner-action" disabled={flow !== null} onClick={() => switchTo(d.serial)}>
                  Zu {deviceLabel(d)} wechseln
                </button>
              ))}
            </div>
          )}
          {errorBanner}
          {!library || !libSerial ? (
            <div className="status">
              {loading ? (
                <p className="muted">Lade Mediathek von {view.label} …</p>
              ) : (
                <>
                  <p>Die Mediathek konnte nicht geladen werden.</p>
                  <button onClick={() => setReloadKey((k) => k + 1)}>Erneut versuchen</button>
                </>
              )}
            </div>
          ) : (
            <Grid
              serial={libSerial}
              entries={visible} byId={byId} zoom={zoom}
              selected={selected} exported={exported}
              onTileClick={onTileClick} onOpen={onOpen} onToggleDay={onToggleDay}
            />
          )}
        </div>
      </div>
      {viewerEntry && libSerial && (
        <Viewer
          serial={libSerial} entry={viewerEntry}
          exported={exported.has(viewerEntry.id)} exportDir={exportDirs.get(libSerial)?.get(viewerEntry.id)}
          selected={selected.has(viewerEntry.id)}
          hasPrev={order.indexOf(viewerEntry.id) > 0} hasNext={order.indexOf(viewerEntry.id) < order.length - 1}
          flowOpen={modalOpen} actionsDisabled={flow !== null || loading || !readySerial}
          disconnected={!connected ? view.banner : null}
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
          onModal={setFlowModal}
        />
      )}
      {flow?.kind === "trash" && (
        <TrashFlow
          serial={flow.serial} entries={flow.entries} exported={exportedFor(exportedBySerial, flow.serial)}
          onError={setError} onClose={closeFlow}
        />
      )}
      {settings}
    </div>
  );
}
