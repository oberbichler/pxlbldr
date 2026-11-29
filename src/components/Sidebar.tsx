import { useMemo } from "react";
import type { Entry } from "../types";
import { mediaCounts, sourceCounts } from "../lib/sources";
import { formatCount } from "../lib/format";
import { Check } from "./Check";

interface Props {
  /** All entries of the library (unfiltered). */
  entries: Entry[];
  visibleCount: number;
  photos: boolean;
  videos: boolean;
  disabledSources: ReadonlySet<string>;
  onPhotos: (on: boolean) => void;
  onVideos: (on: boolean) => void;
  onDisabledSources: (off: Set<string>) => void;
}

/** Left sidebar: media type and source toggles (each independently on/off). */
export function Sidebar(p: Props) {
  const media = useMemo(() => mediaCounts(p.entries), [p.entries]);
  const sources = useMemo(() => sourceCounts(p.entries), [p.entries]);

  const toggleSource = (name: string) => {
    const next = new Set(p.disabledSources);
    if (next.has(name)) next.delete(name);
    else next.add(name);
    p.onDisabledSources(next);
  };
  const allOn = sources.every((s) => !p.disabledSources.has(s.name));
  const allOff = sources.every((s) => p.disabledSources.has(s.name));

  return (
    <nav className="sidebar" aria-label="Filter">
      <div className="sidebar-scroll">
        <section>
          <h3 className="sidebar-head">Medien</h3>
          <Toggle label="Fotos" count={media.photos} on={p.photos} onClick={() => p.onPhotos(!p.photos)} />
          <Toggle label="Videos" count={media.videos} on={p.videos} onClick={() => p.onVideos(!p.videos)} />
        </section>
        <section>
          <h3 className="sidebar-head">
            <span>Quellen</span>
            <span className="sidebar-links">
              <button type="button" className="link" disabled={allOn} onClick={() => p.onDisabledSources(new Set())}>
                Alle
              </button>
              <button
                type="button" className="link" disabled={allOff}
                onClick={() => p.onDisabledSources(new Set([...p.disabledSources, ...sources.map((s) => s.name)]))}
              >
                Keine
              </button>
            </span>
          </h3>
          {sources.map((s) => (
            <Toggle
              key={s.name} label={s.name} count={s.count}
              on={!p.disabledSources.has(s.name)} onClick={() => toggleSource(s.name)}
            />
          ))}
        </section>
      </div>
      <div className="sidebar-foot">
        {formatCount(p.visibleCount)} von {formatCount(p.entries.length)} sichtbar
      </div>
    </nav>
  );
}

function Toggle({ label, count, on, onClick }: { label: string; count: number; on: boolean; onClick: () => void }) {
  return (
    <button
      type="button" role="checkbox" aria-checked={on}
      className={on ? "side-row" : "side-row off"} onClick={onClick}
    >
      <Check state={on ? "on" : "off"} />
      <span className="side-name ellipsis" title={label}>{label}</span>
      <span className="side-count">{formatCount(count)}</span>
    </button>
  );
}
