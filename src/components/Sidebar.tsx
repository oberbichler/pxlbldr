import { useEffect, useMemo, useRef, useState } from "react";
import type { DeviceInfo, Entry, Library } from "../types";
import { deviceLabel, isReady, stateText, type Indicator } from "../lib/connection";
import { PhoneIcon } from "./ConnectScreen";
import { facetCounts } from "../lib/sources";
import type { MediaChoice } from "../lib/prefs";
import { pct, storageSplit } from "../lib/storage";
import { formatBytes, formatCount } from "../lib/format";
import { Check } from "./Check";

interface Props {
  width: number;
  /** Phone whose library is shown. */
  serial: string;
  deviceName: string;
  /** All listed phones (for "Wechseln"). */
  devices: DeviceInfo[];
  /** Switching is locked while an export/trash flow is open. */
  switchLocked: boolean;
  onSwitch: (serial: string) => void;
  indicator: Indicator;
  /** All entries of the library (unfiltered). */
  entries: Entry[];
  /** Phone storage (`null` when unknown: the bar is hidden). */
  storage: Library["storage"];
  visibleCount: number;
  media: MediaChoice;
  disabledSources: ReadonlySet<string>;
  year: string | null;
  onMedia: (m: MediaChoice) => void;
  onDisabledSources: (off: Set<string>) => void;
  onYear: (year: string | null) => void;
}

const MEDIA: { key: MediaChoice; label: string }[] = [
  { key: "all", label: "Alle" },
  { key: "photos", label: "Fotos" },
  { key: "videos", label: "Videos" },
];

/** Left sidebar: phone, storage, media type (one), year (one or all), sources (several). */
export function Sidebar(p: Props) {
  // Each count shows how many entries the control stands for under the other filters.
  const { media, sources, years, allYears } = useMemo(
    () => facetCounts(p.entries, { media: p.media, disabledSources: p.disabledSources, year: p.year }),
    [p.entries, p.media, p.disabledSources, p.year],
  );

  const toggleSource = (name: string) => {
    const next = new Set(p.disabledSources);
    if (next.has(name)) next.delete(name);
    else next.add(name);
    p.onDisabledSources(next);
  };
  const allOn = sources.every((s) => !p.disabledSources.has(s.name));
  const allOff = sources.every((s) => p.disabledSources.has(s.name));
  return (
    <nav className="sidebar" aria-label="Filter" style={{ width: p.width }}>
      <div className="phone-card">
        <DeviceMenu
          serial={p.serial} name={p.deviceName} devices={p.devices} locked={p.switchLocked}
          tone={p.indicator.tone} onSwitch={p.onSwitch}
        />
        <StorageBar entries={p.entries} storage={p.storage} />
      </div>
      <div className="sidebar-scroll">
        <section>
          <h3 className="sidebar-head">Medientyp</h3>
          <div className="segmented" role="radiogroup" aria-label="Medientyp">
            {MEDIA.map((m) => (
              <button
                key={m.key} type="button" role="radio" aria-checked={p.media === m.key}
                className={p.media === m.key ? "on" : undefined} onClick={() => p.onMedia(m.key)}
                title={`${formatCount(media[m.key])} ${m.key === "videos" ? "Videos" : m.key === "photos" ? "Fotos" : "Elemente"}`}
              >
                {m.label}
              </button>
            ))}
          </div>
        </section>
        <section>
          <h3 className="sidebar-head"><label htmlFor="year-select">Jahr</label></h3>
          <div className="select-wrap">
            <select
              id="year-select" value={p.year ?? ""}
              onChange={(e) => p.onYear(e.target.value === "" ? null : e.target.value)}
            >
              <option value="">Alle Jahre ({formatCount(allYears)})</option>
              {years.map((y) => (
                <option key={y.year} value={y.year}>{y.year} ({formatCount(y.count)})</option>
              ))}
            </select>
          </div>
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
        <div>{formatCount(p.visibleCount)} von {formatCount(p.entries.length)} sichtbar</div>
        <div className={`conn conn-${p.indicator.tone}`} role="status">
          <span className="dot" aria-hidden="true" />
          <span className="ellipsis" title={p.indicator.text}>{p.indicator.text}</span>
        </div>
      </div>
    </nav>
  );
}

/** Phone storage as one bar: photos, videos, other, free (all from the loaded library + `df`). */
function StorageBar({ entries, storage }: { entries: Entry[]; storage: Library["storage"] }) {
  const s = useMemo(() => storageSplit(entries, storage), [entries, storage]);
  if (!s) return null;
  const parts = [
    { key: "photos", label: "Fotos", bytes: s.photos },
    { key: "videos", label: "Videos", bytes: s.videos },
    { key: "other", label: "Sonstiges", bytes: s.other },
  ];
  return (
    <div
      className="storage"
      title="Speicher für Apps und Daten. Fotos im Android-Papierkorb belegen weiter Platz, bis sie nach 30 Tagen gelöscht werden."
    >
      <div className="storage-head">
        <span>Speicher</span>
        <span><b>{formatBytes(s.free)}</b> frei von {formatBytes(s.total)}</span>
      </div>
      <div className="storage-bar" role="img"
        aria-label={`Fotos ${formatBytes(s.photos)}, Videos ${formatBytes(s.videos)}, Sonstiges ${formatBytes(s.other)}, frei ${formatBytes(s.free)}`}>
        {parts.map((x) => <i key={x.key} className={`seg-${x.key}`} style={{ width: `${pct(x.bytes, s.total)}%` }} />)}
      </div>
      <div className="storage-legend">
        {parts.map((x) => (
          <span key={x.key}><i className={`seg-${x.key}`} />{x.label} {formatBytes(x.bytes)}</span>
        ))}
      </div>
    </div>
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

function DeviceMenu({ serial, name, devices, locked, tone, onSwitch }: {
  serial: string; name: string; devices: DeviceInfo[]; locked: boolean; tone: Indicator["tone"];
  onSwitch: (serial: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (locked) setOpen(false);
  }, [locked]);
  useEffect(() => {
    if (!open) return;
    const onDown = (ev: MouseEvent) => {
      if (!ref.current?.contains(ev.target as Node)) setOpen(false);
    };
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        ev.stopPropagation();
        setOpen(false);
      }
    };
    document.addEventListener("mousedown", onDown);
    window.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("keydown", onKey, true);
    };
  }, [open]);
  const listed = devices.some((d) => d.serial === serial) ? devices : [{ serial, state: "Getrennt", model: null }, ...devices];
  return (
    <div className="device-menu" ref={ref}>
      <div className={`device-current conn-${tone}`}>
        <PhoneIcon />
        <span className="device-current-text">
          <strong className="ellipsis" title={name}>{name}</strong>
          <span className="serial ellipsis">{serial}</span>
        </span>
        <button
          type="button" className="link" disabled={locked} aria-haspopup="menu" aria-expanded={open}
          title={locked ? "Während Export/Löschen nicht möglich" : "Anderes Handy wählen"}
          onClick={() => setOpen((o) => !o)}
        >
          Wechseln ▾
        </button>
      </div>
      {open && (
        <div className="device-list" role="menu">
          {listed.map((d) => {
            const current = d.serial === serial;
            const ready = isReady(d);
            return (
              <button
                key={d.serial} type="button" role="menuitem" className={current ? "device-item current" : "device-item"}
                disabled={!ready || current}
                onClick={() => {
                  setOpen(false);
                  onSwitch(d.serial);
                }}
              >
                <span className="device-item-text">
                  <span className="ellipsis">{current ? name : deviceLabel(d)}</span>
                  <span className="serial ellipsis">{d.serial}</span>
                </span>
                <span className={`chip chip-${ready ? "ok" : d.state === "unauthorized" ? "wait" : "bad"}`}>
                  <span className="dot" aria-hidden="true" />
                  {current && ready ? "Aktiv" : stateText(d.state)}
                </span>
              </button>
            );
          })}
        </div>
      )}
    </div>
  );
}
