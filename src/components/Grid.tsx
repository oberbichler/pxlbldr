import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Entry } from "../types";
import { buildRows } from "../lib/layout";
import { thumbUrl } from "../api";
import { checkState, tileClickAction } from "../lib/selection";
import { Check } from "./Check";
import { formatDuration } from "../lib/meta";
import { Timeline } from "./Timeline";
import { monthOffsets } from "../lib/timeline";

const GAP = 4;
const PAD = 12;
/** Right padding: room for the timeline rail. */
const PAD_RIGHT = 56;
const MONTH_H = 44;
const DAY_H = 40;
const YEAR_H = 64;

export interface ClickMods {
  shift: boolean;
  meta: boolean;
}

interface Props {
  serial: string;
  /** Filtered entries, newest first. */
  entries: Entry[];
  byId: Map<number, Entry>;
  zoom: number;
  selected: Set<number>;
  exported: ReadonlySet<number>;
  onTileClick: (id: number, mods: ClickMods) => void;
  onOpen: (id: number) => void;
  onToggleDay: (ids: number[]) => void;
}

export function Grid({ serial, entries, byId, zoom, selected, exported, onTileClick, onOpen, onToggleDay }: Props) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);

  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const update = () => setWidth(el.clientWidth - PAD - PAD_RIGHT);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // `zoom` is the target row height of the justified layout.
  const rows = useMemo(() => buildRows(entries, width, zoom, GAP), [entries, width, zoom]);

  const sizeOf = (i: number) => {
    const r = rows[i];
    return r.kind === "year" ? YEAR_H : r.kind === "month" ? MONTH_H : r.kind === "day" ? DAY_H : r.height + GAP;
  };
  const months = useMemo(() => monthOffsets(rows, sizeOf, PAD), [rows]);


  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: sizeOf,
    overscan: 6,
    paddingStart: PAD,
    paddingEnd: PAD,
  });

  // Row sizes are fixed per layout; re-measure when the layout changes.
  useEffect(() => virtualizer.measure(), [virtualizer, rows]);

  return (
    <div className="grid-wrap">
      <div className={selected.size > 0 ? "grid-scroll selecting" : "grid-scroll"} ref={scrollRef}>
        {entries.length === 0 && <p className="empty">Keine Elemente für diesen Filter.</p>}
        <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
          {virtualizer.getVirtualItems().map((v) => {
            const row = rows[v.index];
            const style = {
              position: "absolute" as const, top: 0, left: PAD, right: PAD_RIGHT,
              height: v.size, transform: `translateY(${v.start}px)`,
            };
            if (row.kind === "year" || row.kind === "month") {
            const state = checkState(selected, row.entryIds);
            const label = row.kind === "year" ? row.year : row.label;
            const what = row.kind === "year" ? "Jahr" : "Monat";
            return (
              <div key={v.key} className={`${row.kind} group group-${state}`} style={style}>
                <button
                  type="button" className="group-toggle"
                  aria-pressed={state === "on" ? true : state === "partial" ? "mixed" : false}
                  title={state === "on" ? `${what} abwählen` : `Ganzes ${what === "Jahr" ? "Jahr" : "Monat"} auswählen (${row.entryIds.length})`}
                  onClick={() => onToggleDay(row.entryIds)}
                >
                  <Check state={state} />
                  <h2>{label}</h2>
                </button>
              </div>
            );
          }
          if (row.kind === "day") {
              const state = checkState(selected, row.entryIds);
              return (
                <div key={v.key} className={`day day-${state}`} style={style}>
                  <button
                    type="button"
                    className="day-toggle"
                    aria-pressed={state === "on" ? true : state === "partial" ? "mixed" : false}
                    title={state === "on" ? "Tag abwählen" : "Ganzen Tag auswählen"}
                    onClick={() => onToggleDay(row.entryIds)}
                  >
                    <Check state={state} />
                    <span>{row.label}</span>
                  </button>
                  <span className="day-count">{row.entryIds.length}</span>
                </div>
              );
            }
            return (
              <div key={v.key} className="tiles" style={{ ...style, gap: GAP }}>
                {row.entryIds.map((id, k) => {
                  const e = byId.get(id);
                  return e ? (
                    <Tile
                      key={id} serial={serial} entry={e} width={row.widths[k]} height={row.height}
                      selected={selected.has(id)} exported={exported.has(id)}
                      onClick={onTileClick} onOpen={onOpen}
                    />
                  ) : null;
                })}
              </div>
            );
          })}
        </div>
      </div>
      <Timeline scrollRef={scrollRef} months={months} totalSize={virtualizer.getTotalSize()} />
    </div>
  );
}

interface TileProps {
  serial: string;
  entry: Entry;
  width: number;
  height: number;
  selected: boolean;
  exported: boolean;
  onClick: (id: number, mods: ClickMods) => void;
  onOpen: (id: number) => void;
}

const Tile = memo(function Tile({ serial, entry, width, height, selected, exported, onClick, onOpen }: TileProps) {
  const [failed, setFailed] = useState(false);
  // A reload (e.g. after the phone reconnected) brings new entry objects: retry missing thumbnails.
  useEffect(() => setFailed(false), [entry]);
  const handle = (onCheck: boolean, ev: MouseEvent) => {
    const mods = { shift: ev.shiftKey, meta: ev.metaKey || ev.ctrlKey };
    const action = tileClickAction(onCheck, mods);
    if (action === "open") onOpen(entry.id);
    else onClick(entry.id, { shift: action === "range", meta: mods.meta });
  };
  return (
    <div
      className={selected ? "tile selected" : "tile"}
      style={{ width, height }}
      title={entry.name}
      onClick={(ev) => handle(false, ev)}
    >
      <div className="tile-media">
        {failed ? (
          <div className="thumb-missing" aria-label="Kein Vorschaubild">{entry.kind === "video" ? "🎞" : "🖼"}</div>
        ) : (
          <img
            loading="lazy" draggable={false} alt=""
            src={thumbUrl(serial, entry.id, entry.sortMs)}
            onError={() => setFailed(true)}
          />
        )}
      </div>
      {entry.kind === "video" && (
        <span className="duration">
          {entry.durationMs !== null ? formatDuration(entry.durationMs) : "Video"}
          <svg viewBox="0 0 10 10" width="9" height="9" aria-hidden="true"><path d="M2 1l7 4-7 4z" fill="currentColor" /></svg>
        </span>
      )}
      <span className="tile-shade" />
      <button
        type="button" className="tile-check" tabIndex={-1}
        aria-pressed={selected} aria-label={selected ? "Abwählen" : "Auswählen"}
        title={selected ? "Abwählen (Shift: Bereich)" : "Auswählen (Shift: Bereich)"}
        onClick={(ev) => {
          ev.stopPropagation();
          handle(true, ev);
        }}
      >
        <Check state={selected ? "on" : "off"} />
      </button>
      <span className="badges">
        {entry.motion && <span className="badge">◉ Motion</span>}
        {entry.raw && <span className="badge">RAW</span>}
        {exported && <span className="badge ok">✓ Kopiert</span>}
      </span>
    </div>
  );
});
