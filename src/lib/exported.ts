/** Entry ids verified by an export in this session, per device serial (ids are only unique per device). */
export type ExportedBySerial = ReadonlyMap<string, ReadonlySet<number>>;

const NONE: ReadonlySet<number> = new Set();

/** Returns a new map with `ids` added for `serial` (the same map if `ids` is empty). */
export function addExported(map: ExportedBySerial, serial: string, ids: number[]): ExportedBySerial {
  if (ids.length === 0) return map;
  const next = new Map(map);
  const set = new Set(map.get(serial) ?? NONE);
  ids.forEach((id) => set.add(id));
  next.set(serial, set);
  return next;
}

/** Exported ids of one device (empty set for unknown devices or no serial). */
export function exportedFor(map: ExportedBySerial, serial: string | null): ReadonlySet<number> {
  return (serial !== null && map.get(serial)) || NONE;
}
