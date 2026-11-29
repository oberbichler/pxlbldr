import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import type { Entry } from "../types";
import { buildRows } from "../lib/layout";
import { gridMetrics } from "../lib/grid";
import { thumbUrl } from "../api";
import { checkState, type CheckState } from "../lib/selection";

const GAP = 4;
const PAD = 12;
const MONTH_H = 44;
const DAY_H = 40;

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
    const update = () => setWidth(el.clientWidth - 2 * PAD);
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const { perRow, tile } = gridMetrics(width, zoom, GAP);
  const rows = useMemo(() => buildRows(entries, perRow), [entries, perRow]);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => {
      const r = rows[i];
      return r.kind === "month" ? MONTH_H : r.kind === "day" ? DAY_H : tile + GAP;
    },
    overscan: 6,
    paddingStart: PAD,
    paddingEnd: PAD,
  });

  // Row sizes are fixed per layout; re-measure when the layout changes.
  useEffect(() => virtualizer.measure(), [virtualizer, rows, tile]);

  return (
    <div className={selected.size > 0 ? "grid-scroll selecting" : "grid-scroll"} ref={scrollRef}>
      {entries.length === 0 && <p className="empty">Keine Elemente für diesen Filter.</p>}
      <div style={{ height: virtualizer.getTotalSize(), position: "relative" }}>
        {virtualizer.getVirtualItems().map((v) => {
          const row = rows[v.index];
          const style = {
            position: "absolute" as const, top: 0, left: PAD, right: PAD,
            height: v.size, transform: `translateY(${v.start}px)`,
          };
          if (row.kind === "month") {
            return <h2 key={v.key} className="month" style={style}>{row.label}</h2>;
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
              {row.entryIds.map((id) => {
                const e = byId.get(id);
                return e ? (
                  <Tile
                    key={id} serial={serial} entry={e} size={tile}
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
  );
}

interface TileProps {
  serial: string;
  entry: Entry;
  size: number;
  selected: boolean;
  exported: boolean;
  onClick: (id: number, mods: ClickMods) => void;
  onOpen: (id: number) => void;
}

const Tile = memo(function Tile({ serial, entry, size, selected, exported, onClick, onOpen }: TileProps) {
  const [failed, setFailed] = useState(false);
  return (
    <div
      className={selected ? "tile selected" : "tile"}
      style={{ width: size, height: size }}
      title={entry.name}
      onClick={(ev) => onClick(entry.id, { shift: ev.shiftKey, meta: ev.metaKey || ev.ctrlKey })}
      onDoubleClick={() => onOpen(entry.id)}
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
      {entry.kind === "video" && !failed && <span className="play" aria-hidden="true">▶</span>}
      <span className="tile-shade" />
      <span className="tile-check"><Check state={selected ? "on" : "off"} /></span>
      <span className="badges">
        {entry.kind === "video" && <span className="badge">▶ Video</span>}
        {entry.motion && <span className="badge">◉ Motion</span>}
        {entry.raw && <span className="badge">RAW</span>}
        {exported && <span className="badge ok">✓ Kopiert</span>}
      </span>
    </div>
  );
});

/** Round check used for both tiles and day headers so selection looks the same everywhere. */
function Check({ state }: { state: CheckState }) {
  return (
    <span className={`check check-${state}`} aria-hidden="true">
      <svg viewBox="0 0 24 24" width="100%" height="100%">
        {state === "on" && <path d="M6.5 12.5l3.5 3.5 7.5-8" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" />}
        {state === "partial" && <path d="M7 12h10" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" />}
      </svg>
    </span>
  );
}
