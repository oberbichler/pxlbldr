import {
  Fragment, useCallback, useEffect, useRef, useState, type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent, type ReactNode,
  type RefObject,
} from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import type { Entry, MediaDetails } from "../types";
import { mediaDetails, motionVideoUrl, originalFileUrl, originalUrl, thumbUrl } from "../api";
import { errorText, formatBytes } from "../lib/format";
import {
  cameraName, formatAltitude, formatAperture, formatDuration, formatExifDateTime, formatExposure, formatFocal,
  formatFullDateTime, formatGps, formatResolution, infoHeader, mapsUrl,
} from "../lib/meta";
import {
  AUTO_HIDE_MS, FIT, chromeVisible, clampPan, fitSize, toggleZoom, wheelZoomFactor, zoomAround,
  type Size, type View,
} from "../lib/viewer";
import { isControl, isTextEntry } from "../lib/keys";
import { Check } from "./Check";

interface Props {
  serial: string;
  entry: Entry;
  /** Verified by an export in this session. */
  exported: boolean;
  /** Folder of that export, when known. */
  exportDir?: string;
  /** Part of the grid selection (shared state). */
  selected: boolean;
  hasPrev: boolean;
  hasNext: boolean;
  /** An export/trash dialog is open on top: keys are left to it, the bar stays visible. */
  flowOpen: boolean;
  /** Copy/trash actions unavailable (flow open, library loading or phone disconnected). */
  actionsDisabled: boolean;
  /** Banner text while the phone is disconnected (null when connected). */
  disconnected?: string | null;
  onPrev: () => void;
  onNext: () => void;
  onClose: () => void;
  onToggleSelect: () => void;
  onCopy: () => void;
  onTake: () => void;
  onTrash: () => void;
}

const INFO_KEY = "pxlbldr.viewerInfoOpen";

function loadInfoOpen(): boolean {
  try {
    return localStorage.getItem(INFO_KEY) === "1";
  } catch {
    return false;
  }
}

function saveInfoOpen(open: boolean) {
  try {
    localStorage.setItem(INFO_KEY, open ? "1" : "0");
  } catch {
    // storage unavailable: the panel state is just not remembered
  }
}

const HDR_KEY = "pxlbldr.viewerHdr";

/** The WebView can cap HDR (Ultra HDR gain-map photos, HDR video) to SDR brightness. */
export const HDR_TOGGLE_SUPPORTED =
  typeof CSS !== "undefined" && CSS.supports?.("dynamic-range-limit", "standard") === true;

function loadHdr(): boolean {
  try {
    return localStorage.getItem(HDR_KEY) === "1";
  } catch {
    return false;
  }
}

function saveHdr(on: boolean) {
  try {
    localStorage.setItem(HDR_KEY, on ? "1" : "0");
  } catch {
    // storage unavailable: HDR just starts off next time
  }
}

/** Top bar visibility: hides after AUTO_HIDE_MS without activity unless pinned. */
function useAutoHide(pinned: boolean): { visible: boolean; poke: () => void } {
  const last = useRef(Date.now());
  const timer = useRef<number | undefined>(undefined);
  const [shown, setShown] = useState(true);
  const poke = useCallback(() => {
    last.current = Date.now();
    setShown(true);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setShown(chromeVisible(last.current, Date.now(), false)), AUTO_HIDE_MS);
  }, []);
  useEffect(() => {
    if (!pinned) poke();
  }, [pinned, poke]);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return { visible: shown || pinned, poke };
}

/** Full-window detail view (Google-Fotos style): media centered on black, overlay top bar,
 * edge arrows, optional info panel on the right. Handles its own keys. */
export function Viewer(p: Props) {
  const { serial, entry, selected, hasPrev, hasNext, actionsDisabled } = p;
  const [infoOpen, setInfoOpen] = useState(loadInfoOpen);
  // Off by default: Pixel photos are Ultra HDR and would glow brighter than the rest of the UI.
  const [hdr, setHdr] = useState(loadHdr);
  // Motion photo: plays the embedded video over the still until it ends or is stopped.
  const [motion, setMotion] = useState(false);
  useEffect(() => setMotion(false), [entry.id]);
  const [menuOpen, setMenuOpen] = useState(false);
  const [barHover, setBarHover] = useState(false);
  const { visible: chrome, poke } = useAutoHide(menuOpen || p.flowOpen || barHover);
  const rootRef = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const videoRef = useRef<HTMLVideoElement>(null);

  const live = useRef({ p, menuOpen });
  live.current = { p, menuOpen };

  useEffect(() => saveInfoOpen(infoOpen), [infoOpen]);
  useEffect(() => saveHdr(hdr), [hdr]);
  useEffect(() => setMenuOpen(false), [entry.id]);
  useEffect(() => rootRef.current?.focus({ preventScroll: true }), []);

  // Close the ⋮ menu on any click outside of it.
  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (ev: PointerEvent) => {
      if (!menuRef.current?.contains(ev.target as Node)) setMenuOpen(false);
    };
    window.addEventListener("pointerdown", onDown, true);
    return () => window.removeEventListener("pointerdown", onDown, true);
  }, [menuOpen]);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      const { p, menuOpen } = live.current;
      if (p.flowOpen || isTextEntry(ev.target)) return;
      poke();
      if (ev.metaKey || ev.ctrlKey || ev.altKey) return;
      switch (ev.key) {
        case "Escape":
          if (document.fullscreenElement) return; // leaves video fullscreen first
          if (menuOpen) setMenuOpen(false);
          else p.onClose();
          break;
        case "ArrowLeft":
          p.onPrev();
          break;
        case "ArrowRight":
          p.onNext();
          break;
        case "x":
        case "X":
          p.onToggleSelect();
          break;
        case "i":
        case "I":
          setInfoOpen((o) => !o);
          break;
        case "m":
        case "M":
          if (p.entry.motion && p.entry.kind !== "video") setMotion((m) => !m);
          break;
        case "h":
        case "H":
          if (HDR_TOGGLE_SUPPORTED) setHdr((h) => !h);
          break;
        case "Delete":
        case "Backspace":
          if (!p.actionsDisabled) p.onTrash();
          break;
        case " ": {
          if (isControl(ev.target) && !(p.entry.kind === "video" && ev.target instanceof HTMLButtonElement)) return;
          if (p.entry.kind === "video") {
            const v = videoRef.current;
            if (!v) return;
            if (v.paused) v.play().catch(() => {});
            else v.pause();
          } else {
            p.onClose();
          }
          break;
        }
        default:
          return;
      }
      ev.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [poke]);

  const thumb = thumbUrl(serial, entry.id, entry.sortMs);
  const title = infoHeader(entry.sortMs);
  return (
    <div
      ref={rootRef} tabIndex={-1}
      className={`viewer${chrome ? "" : " idle"}${hdr ? " hdr" : ""}`}
      role="dialog" aria-modal="true" aria-label={entry.name}
      onMouseMove={poke} onPointerDown={poke}
    >
      <header className="viewer-top" data-tauri-drag-region
        onMouseEnter={() => setBarHover(true)} onMouseLeave={() => setBarHover(false)}>
        <button type="button" className="vbtn vback" onClick={p.onClose}
          aria-label="Zurück zur Übersicht" title="Zurück zur Übersicht (Esc)">
          <Icon d="M14.5 5.5 8 12l6.5 6.5" size={16} />
          <span>Übersicht</span>
        </button>
        <div className="viewer-title" data-tauri-drag-region>
          <strong>{title.date}</strong>
          <span className="ellipsis" title={entry.name}>{title.time} · {entry.name}</span>
        </div>
        <span className="vsep" aria-hidden="true" />
        <button type="button" className={selected ? "vbtn vcheck on" : "vbtn vcheck"} onClick={p.onToggleSelect}
          aria-pressed={selected} aria-label={selected ? "Abwählen" : "Auswählen"}
          title={selected ? "Abwählen (X)" : "Auswählen (X)"}>
          <Check state={selected ? "on" : "off"} />
        </button>
        {entry.motion && entry.kind !== "video" && (
          <div className="vseg" role="radiogroup" aria-label="Motion-Foto">
            <button type="button" role="radio" aria-checked={!motion} className={motion ? undefined : "on"}
              onClick={() => setMotion(false)} title="Standbild (M)">Foto</button>
            <button type="button" role="radio" aria-checked={motion} className={motion ? "on" : undefined}
              onClick={() => setMotion(true)} title="Bewegung abspielen (M)">Bewegung</button>
          </div>
        )}
        {HDR_TOGGLE_SUPPORTED && (
          <button type="button" className={hdr ? "vbtn vhdr active" : "vbtn vhdr"} onClick={() => setHdr((h) => !h)}
            aria-pressed={hdr} aria-label="HDR"
            title={hdr ? "HDR aus: Helligkeit wie der Rest der App (H)" : "HDR an: volle Helligkeit bei HDR-Fotos und -Videos (H)"}>
            HDR
          </button>
        )}
        <button type="button" className="vbtn" onClick={p.onCopy} disabled={actionsDisabled}
          aria-label="Kopieren" title="Kopieren – in einen neuen Ordner exportieren">
          <Icon d="M12 4v11M7 10.5l5 5 5-5M5 19.5h14" size={18} />
        </button>
        <button type="button" className="vbtn" onClick={p.onTrash} disabled={actionsDisabled}
          aria-label="In den Papierkorb" title="In den Papierkorb (Entf)">
          <Icon d="M4.5 7h15M10 4h4M6.5 7l.9 12.1a1.5 1.5 0 0 0 1.5 1.4h6.2a1.5 1.5 0 0 0 1.5-1.4L17.5 7M10 10.5v6.5M14 10.5v6.5" size={18} />
        </button>
        <button type="button" className={infoOpen ? "vbtn active" : "vbtn"} onClick={() => setInfoOpen((o) => !o)}
          aria-pressed={infoOpen} aria-label="Info" title={infoOpen ? "Info ausblenden (I)" : "Info einblenden (I)"}>
          <IconInfo size={18} />
        </button>
        <div className="viewer-menu-wrap" ref={menuRef}>
          <button type="button" className={menuOpen ? "vbtn active" : "vbtn"} onClick={() => setMenuOpen((o) => !o)}
            aria-haspopup="menu" aria-expanded={menuOpen} aria-label="Weitere Optionen" title="Weitere Optionen">
            <svg viewBox="0 0 24 24" width="18" height="18" aria-hidden="true">
              <circle cx="5.5" cy="12" r="1.7" fill="currentColor" />
              <circle cx="12" cy="12" r="1.7" fill="currentColor" />
              <circle cx="18.5" cy="12" r="1.7" fill="currentColor" />
            </svg>
          </button>
          {menuOpen && (
            <div className="viewer-menu" role="menu">
              <button type="button" role="menuitem" disabled={actionsDisabled} autoFocus
                onClick={() => {
                  setMenuOpen(false);
                  p.onTake();
                }}>
                Übernehmen &amp; vom Handy löschen
              </button>
              <div className="viewer-menu-info" role="menuitem" aria-disabled="true">
                <span className="muted">Im Ordner auf dem Handy:</span>
                <span className="path">{entry.relDir}</span>
              </div>
            </div>
          )}
        </div>
      </header>
      <div className="viewer-body">
      <div className="viewer-stage">
        {entry.kind === "video"
          ? <VideoView key={entry.id} serial={serial} id={entry.id} thumb={thumb} videoRef={videoRef} />
          : (
            <ImageView
              key={entry.id} src={originalUrl(serial, entry.id, entry.sortMs)} thumb={thumb}
              dims={{ w: entry.width, h: entry.height }}
            />
          )}

        {motion && entry.kind !== "video" && (
          <MotionView key={entry.id} serial={serial} id={entry.id} onDone={() => setMotion(false)} />
        )}

        {p.disconnected && <div className="viewer-offline" role="status">{p.disconnected}</div>}

        <div className="viewer-edge left">
          <button type="button" className="viewer-nav" onClick={p.onPrev} disabled={!hasPrev}
            aria-label="Vorheriges" title="Vorheriges (←)">
            <Icon d="M14.5 5.5 8 12l6.5 6.5" />
          </button>
        </div>
        <div className="viewer-edge right">
          <button type="button" className="viewer-nav" onClick={p.onNext} disabled={!hasNext}
            aria-label="Nächstes" title="Nächstes (→)">
            <Icon d="M9.5 5.5 16 12l-6.5 6.5" />
          </button>
        </div>

      </div>

      <aside className={infoOpen ? "viewer-info open" : "viewer-info"} aria-label="Info" inert={!infoOpen}>
        <div className="viewer-info-inner">
          <div className="viewer-info-head">
            <button type="button" className="vbtn" onClick={() => setInfoOpen(false)}
              aria-label="Info schließen" title="Info schließen (I)">
              <Icon d="M6 6l12 12M18 6 6 18" />
            </button>
            <h2>Info</h2>
          </div>
          <MetaPanel serial={serial} entry={entry} exported={p.exported} exportDir={p.exportDir} />
        </div>
      </aside>
      </div>
    </div>
  );
}

/** Stroke icon on a 24×24 grid. */
function Icon({ d, size = 20 }: { d: string; size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
      <path d={d} fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" />
    </svg>
  );
}

function IconInfo({ size = 20 }: { size?: number }) {
  return (
    <svg viewBox="0 0 24 24" width={size} height={size} aria-hidden="true">
      <circle cx="12" cy="12" r="8.5" fill="none" stroke="currentColor" strokeWidth="1.8" />
      <path d="M12 11v5.5" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" />
      <circle cx="12" cy="7.8" r="1.1" fill="currentColor" />
    </svg>
  );
}

const ICON_FILE = "M7 3.5h6.5L18 8v11a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 19V5a1.5 1.5 0 0 1 1-1.5zM13.5 3.5V8H18";
const ICON_CAMERA = "M4.5 8.5A1.5 1.5 0 0 1 6 7h2l1.5-2h5L16 7h2a1.5 1.5 0 0 1 1.5 1.5v9A1.5 1.5 0 0 1 18 19H6a1.5 1.5 0 0 1-1.5-1.5zM12 16a3 3 0 1 0 0-6 3 3 0 0 0 0 6z";
const ICON_PIN = "M12 21s6-5.6 6-11a6 6 0 0 0-12 0c0 5.4 6 11 6 11zM12 12.5a2.5 2.5 0 1 0 0-5 2.5 2.5 0 0 0 0 5z";

type Row = [label: string, value: ReactNode | null | undefined];

function Section({ icon, title, rows, children }: { icon: ReactNode; title: string; rows: Row[]; children?: ReactNode }) {
  const shown = rows.filter(([, v]) => v !== null && v !== undefined && v !== "");
  if (shown.length === 0 && !children) return null;
  return (
    <section className="info-section">
      <span className="info-icon">{icon}</span>
      <div className="info-body">
        <h3>{title}</h3>
        {shown.length > 0 && (
          <dl>
            {shown.map(([label, value]) => (
              <Fragment key={label}>
                <dt>{label}</dt>
                <dd>{value}</dd>
              </Fragment>
            ))}
          </dl>
        )}
        {children}
      </div>
    </section>
  );
}

/** EXIF details per `serial:id:sortMs`, kept for the session (read once per item). */
const detailsCache = new Map<string, MediaDetails>();

/** Loads EXIF details for images (debounced so flipping through ←/→ does not queue reads). */
function useDetails(serial: string, entry: Entry): { details: MediaDetails | null; loading: boolean; error: string | null } {
  const key = `${serial}:${entry.id}:${entry.sortMs}`;
  const isImage = entry.kind !== "video";
  const [state, setState] = useState<{ key: string; details: MediaDetails | null; error: string | null }>(
    { key: "", details: null, error: null },
  );
  useEffect(() => {
    if (!isImage) return;
    const cached = detailsCache.get(key);
    if (cached) {
      setState({ key, details: cached, error: null });
      return;
    }
    let alive = true;
    const t = setTimeout(() => {
      mediaDetails(serial, entry.id).then(
        (d) => {
          detailsCache.set(key, d);
          if (alive) setState({ key, details: d, error: null });
        },
        (e) => alive && setState({ key, details: null, error: errorText(e) }),
      );
    }, 120);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [key, isImage, serial, entry.id]);
  if (!isImage) return { details: null, loading: false, error: null };
  const cached = detailsCache.get(key);
  if (cached) return { details: cached, loading: false, error: null };
  const current = state.key === key;
  return { details: current ? state.details : null, loading: !current, error: current ? state.error : null };
}

function MetaPanel({ serial, entry, exported, exportDir }: { serial: string; entry: Entry; exported: boolean; exportDir?: string }) {
  const { details: d, loading, error } = useDetails(serial, entry);
  const yesNo = (b: boolean) => (b ? "Ja" : "Nein");
  const taken = (d?.takenLocal && formatExifDateTime(d.takenLocal, d.offset)) || formatFullDateTime(entry.sortMs);
  const head = infoHeader(entry.sortMs, d?.takenLocal, d?.offset);
  const hasGps = d?.lat != null && d?.lon != null;
  return (
    <div className="info">
      <div className="info-date">
        <div className="info-date-main">{head.date}</div>
        <div className="info-date-time">{head.time}</div>
      </div>
      <Section
        icon={<Icon d={ICON_FILE} />} title="Datei"
        rows={[
          ["Name", entry.name],
          ["Ordner", <span className="path">{entry.relDir}</span>],
          ["Größe", formatBytes(entry.totalSize)],
          ["Typ", entry.mime],
          ["Auflösung", formatResolution(entry.width, entry.height)],
          ["Dauer", entry.kind === "video" && entry.durationMs != null ? formatDuration(entry.durationMs) : null],
        ]}
      />
      <Section
        icon={<Icon d={ICON_CAMERA} />} title="Aufnahme"
        rows={[
          ["Datum & Uhrzeit", taken],
          ["Kamera", d ? cameraName(d.make, d.model) : null],
          ["Objektiv", d?.lens],
          ["Blende", d?.fNumber != null ? formatAperture(d.fNumber) : null],
          ["Belichtung", d?.exposureS != null ? formatExposure(d.exposureS) : null],
          ["ISO", d?.iso != null ? String(d.iso) : null],
          ["Brennweite", d?.focalMm != null ? formatFocal(d.focalMm, d.focal35mm) : null],
        ]}
      >
        {loading && <p className="info-note">Lade Metadaten …</p>}
        {error && <p className="info-note">Metadaten nicht lesbar: {error}</p>}
      </Section>
      {hasGps && (
        <Section
          icon={<Icon d={ICON_PIN} />} title="Ort"
          rows={[
            ["Position", formatGps(d.lat!, d.lon!)],
            ["Höhe", d.altM != null ? formatAltitude(d.altM) : null],
          ]}
        >
          <button
            type="button" className="text-button"
            onClick={() => openUrl(mapsUrl(d.lat!, d.lon!, entry.name)).catch(() => {})}
          >
            In Karten öffnen
          </button>
        </Section>
      )}
      <Section
        icon={<IconInfo />} title="Status"
        rows={[
          ["Motion Photo", yesNo(entry.motion)],
          ["RAW-Paar", entry.raw ? `Ja (${entry.members.length} Dateien)` : "Nein"],
          ["In dieser Sitzung kopiert", yesNo(exported)],
          ["Exportordner", exported && exportDir ? <span className="path">{exportDir}</span> : null],
        ]}
      />
    </div>
  );
}

function Unavailable({ detail }: { detail?: string }) {
  return (
    <div className="viewer-msg">
      <p>Vorschau nicht verfügbar</p>
      {detail && <p className="muted">{detail}</p>}
    </div>
  );
}

/** Measures an element's content box. */
function useBoxSize(ref: RefObject<HTMLElement | null>): Size {
  const [size, setSize] = useState<Size>({ w: 0, h: 0 });
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => setSize((s) => (s.w === el.clientWidth && s.h === el.clientHeight ? s : { w: el.clientWidth, h: el.clientHeight }));
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, [ref]);
  return size;
}

type GestureLike = Event & { scale: number; clientX: number; clientY: number };

/** Original image with the blurred thumbnail as placeholder; zoom 1×–4× (double-click, wheel,
 * pinch) around the pointer and drag to pan. Remounted per entry, so zoom resets on navigation. */
function ImageView({ src, thumb, dims }: { src: string; thumb: string; dims: Size }) {
  const boxRef = useRef<HTMLDivElement>(null);
  const box = useBoxSize(boxRef);
  const [state, setState] = useState<"loading" | "ok" | "error">("loading");
  const [natural, setNatural] = useState<Size | null>(null);
  const [thumbSize, setThumbSize] = useState<Size | null>(null);
  const [thumbFailed, setThumbFailed] = useState(false);
  const [view, setView] = useState<View>(FIT);
  const [animate, setAnimate] = useState(false);
  const [dragging, setDragging] = useState(false);
  const drag = useRef<{ id: number; x: number; y: number; vx: number; vy: number } | null>(null);

  const fit = natural ? fitSize(natural, box) : { w: 0, h: 0 };
  const v = clampPan(view, fit, box);
  const zoomable = state === "ok" && fit.w > 0;

  const live = useRef({ fit, box, zoomable, v });
  live.current = { fit, box, zoomable, v };

  // Wheel / pinch: native listeners (React's wheel listener is passive, so it can't preventDefault).
  useEffect(() => {
    const el = boxRef.current;
    if (!el) return;
    const point = (x: number, y: number) => {
      const r = el.getBoundingClientRect();
      return { x: x - r.left - r.width / 2, y: y - r.top - r.height / 2 };
    };
    let gesture: View | null = null; // WebKit pinch (GestureEvent) in progress
    const onWheel = (ev: WheelEvent) => {
      ev.preventDefault();
      const { fit, box, zoomable } = live.current;
      if (!zoomable || (gesture && ev.ctrlKey)) return;
      const p = point(ev.clientX, ev.clientY);
      setAnimate(false);
      setView((cur) => {
        const c = clampPan(cur, fit, box);
        return zoomAround(c, c.s * wheelZoomFactor(ev.deltaY, ev.deltaMode, ev.ctrlKey), p, fit, box);
      });
    };
    const onGestureStart = (ev: Event) => {
      ev.preventDefault();
      gesture = live.current.v;
    };
    const onGestureChange = (ev: Event) => {
      ev.preventDefault();
      const g = ev as GestureLike;
      const { fit, box, zoomable } = live.current;
      if (!zoomable || !gesture) return;
      const base = gesture;
      setAnimate(false);
      setView(zoomAround(base, base.s * g.scale, point(g.clientX, g.clientY), fit, box));
    };
    const onGestureEnd = (ev: Event) => {
      ev.preventDefault();
      gesture = null;
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    el.addEventListener("gesturestart", onGestureStart);
    el.addEventListener("gesturechange", onGestureChange);
    el.addEventListener("gestureend", onGestureEnd);
    return () => {
      el.removeEventListener("wheel", onWheel);
      el.removeEventListener("gesturestart", onGestureStart);
      el.removeEventListener("gesturechange", onGestureChange);
      el.removeEventListener("gestureend", onGestureEnd);
    };
  }, []);

  const onDoubleClick = (ev: ReactMouseEvent<HTMLDivElement>) => {
    if (!zoomable || !natural) return;
    const r = ev.currentTarget.getBoundingClientRect();
    const p = { x: ev.clientX - r.left - r.width / 2, y: ev.clientY - r.top - r.height / 2 };
    setAnimate(true);
    setView(toggleZoom(v, p, natural, fit, box));
  };
  const onPointerDown = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (ev.button !== 0 || v.s <= 1) return;
    ev.currentTarget.setPointerCapture(ev.pointerId);
    drag.current = { id: ev.pointerId, x: ev.clientX, y: ev.clientY, vx: v.x, vy: v.y };
    setAnimate(false);
    setDragging(true);
  };
  const onPointerMove = (ev: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d || d.id !== ev.pointerId) return;
    setView(clampPan({ s: v.s, x: d.vx + ev.clientX - d.x, y: d.vy + ev.clientY - d.y }, fit, box));
  };
  const endDrag = (ev: ReactPointerEvent<HTMLDivElement>) => {
    if (drag.current?.id !== ev.pointerId) return;
    drag.current = null;
    setDragging(false);
  };

  // Placeholder: thumbnail aspect (rotation-safe) scaled to the original's size.
  let placeholder: Size | null = null;
  if (thumbSize && thumbSize.w > 0 && thumbSize.h > 0) {
    const long = Math.max(dims.w, dims.h) || 100_000;
    const a = thumbSize.w / thumbSize.h;
    placeholder = fitSize(a >= 1 ? { w: long, h: long / a } : { w: long * a, h: long }, box);
  }

  const cursor = !zoomable ? undefined : v.s > 1 ? (dragging ? "grabbing" : "grab") : "zoom-in";
  return (
    <div
      ref={boxRef} className="viewer-media-box" style={{ cursor }}
      onDoubleClick={onDoubleClick} onPointerDown={onPointerDown} onPointerMove={onPointerMove}
      onPointerUp={endDrag} onPointerCancel={endDrag}
    >
      {state !== "ok" && !thumbFailed && state !== "error" && (
        <img
          className="viewer-placeholder" src={thumb} alt="" draggable={false}
          style={placeholder ? { width: placeholder.w, height: placeholder.h } : { visibility: "hidden" }}
          onLoad={(e) => setThumbSize({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight })}
          onError={() => setThumbFailed(true)}
        />
      )}
      {state === "loading" && thumbFailed && <div className="viewer-msg muted">Lade Original …</div>}
      {state === "error" ? <Unavailable /> : (
        <img
          className="viewer-image" src={src} alt="" draggable={false}
          style={{
            ...(state === "ok" && fit.w > 0 ? { width: fit.w, height: fit.h } : { visibility: "hidden" }),
            transform: `translate(${v.x}px, ${v.y}px) scale(${v.s})`,
            transition: animate ? "transform 0.22s ease" : "none",
          }}
          onLoad={(e) => {
            setNatural({ w: e.currentTarget.naturalWidth, h: e.currentTarget.naturalHeight });
            setState("ok");
          }}
          onError={() => setState("error")}
        />
      )}
    </div>
  );
}

function VideoView({ serial, id, thumb, videoRef }: {
  serial: string;
  id: number;
  thumb: string;
  videoRef: RefObject<HTMLVideoElement | null>;
}) {
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    originalFileUrl(serial, id).then(
      (u) => alive && setUrl(u),
      (e) => alive && setError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, [serial, id]);
  // Focus the player so Space plays/pauses natively.
  useEffect(() => {
    if (url) videoRef.current?.focus({ preventScroll: true });
  }, [url, videoRef]);
  if (error) return <div className="viewer-media-box"><Unavailable detail={error} /></div>;
  if (!url) {
    return (
      <div className="viewer-media-box">
        <img className="viewer-placeholder contain" src={thumb} alt="" draggable={false} />
        <div className="viewer-msg muted">Lade Original …</div>
      </div>
    );
  }
  return (
    <div className="viewer-media-box">
      <video
        ref={videoRef} className="viewer-video" src={url} controls autoPlay
        onError={() => setError("Video kann nicht abgespielt werden.")}
      />
    </div>
  );
}

/** The video of a motion photo over the still; plays once with sound, then returns to the still. */
function MotionView({ serial, id, onDone }: { serial: string; id: number; onDone: () => void }) {
  const [url, setUrl] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let alive = true;
    motionVideoUrl(serial, id).then(
      (u) => alive && setUrl(u),
      (e) => alive && setError(errorText(e)),
    );
    return () => {
      alive = false;
    };
  }, [serial, id]);
  if (error) return <div className="viewer-motion-msg" role="status">{error}</div>;
  if (!url) return <div className="viewer-motion-msg muted" role="status">Lade Bewegung …</div>;
  return (
    <div className="viewer-motion" onClick={onDone}>
      <video src={url} autoPlay playsInline onEnded={onDone} onError={() => setError("Bewegung kann nicht abgespielt werden.")} />
    </div>
  );
}
