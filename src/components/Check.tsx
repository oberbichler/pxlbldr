import type { CheckState } from "../lib/selection";

/** Round check used for tiles, day headers and sidebar toggles so state looks the same everywhere. */
export function Check({ state }: { state: CheckState }) {
  return (
    <span className={`check check-${state}`} aria-hidden="true">
      <svg viewBox="0 0 24 24" width="100%" height="100%">
        {state === "on" && <path d="M6.5 12.5l3.5 3.5 7.5-8" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" strokeLinejoin="round" />}
        {state === "partial" && <path d="M7 12h10" fill="none" stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" />}
      </svg>
    </span>
  );
}
