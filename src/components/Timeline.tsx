import { useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent, type RefObject } from "react";
import {
  formatMonth, monthAt, railMarks, railToScroll, scrollToRail, type MonthMark,
} from "../lib/timeline";

/** Vertical inset of the rail inside its column (px). */
const INSET = 12;
/** How long the position label stays after scrolling stopped (ms). */
const LABEL_LINGER_MS = 900;

interface Props {
  scrollRef: RefObject<HTMLDivElement | null>;
  months: MonthMark[];
  /** Total content height; changes re-measure the scroll range. */
  totalSize: number;
}

/** Google-Fotos-style timeline on the right edge: year labels and month dots at their scroll
 * position, a hover line with the month, click or drag to jump, wheel passes through to the grid. */
export function Timeline({ scrollRef, months, totalSize }: Props) {
  const railRef = useRef<HTMLDivElement>(null);
  const [railH, setRailH] = useState(0);
  const [maxScroll, setMaxScroll] = useState(0);
  const [scrollTop, setScrollTop] = useState(0);
  const [hoverY, setHoverY] = useState<number | null>(null);
  const [dragging, setDragging] = useState(false);
  const [scrolling, setScrolling] = useState(false);
  const lingerTimer = useRef(0);

  // Rail height and scroll range follow the window size and the content.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    const rail = railRef.current;
    if (!el || !rail) return;
    const measure = () => {
      setRailH(Math.max(0, rail.clientHeight - 2 * INSET));
      setMaxScroll(Math.max(0, el.scrollHeight - el.clientHeight));
      setScrollTop(el.scrollTop);
    };
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    ro.observe(rail);
    return () => ro.disconnect();
  }, [scrollRef, totalSize]);

  useEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    let frame = 0;
    const onScroll = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        setScrollTop(el.scrollTop);
        setMaxScroll(Math.max(0, el.scrollHeight - el.clientHeight));
      });
      setScrolling(true);
      clearTimeout(lingerTimer.current);
      lingerTimer.current = window.setTimeout(() => setScrolling(false), LABEL_LINGER_MS);
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      el.removeEventListener("scroll", onScroll);
      cancelAnimationFrame(frame);
      clearTimeout(lingerTimer.current);
    };
  }, [scrollRef]);

  const marks = useMemo(() => railMarks(months, maxScroll, railH), [months, maxScroll, railH]);

  if (months.length === 0 || maxScroll <= 0) {
    return <div className="timeline" ref={railRef} aria-hidden="true" />;
  }

  const railY = (ev: PointerEvent) => {
    const r = railRef.current!.getBoundingClientRect();
    return Math.min(Math.max(ev.clientY - r.top - INSET, 0), railH);
  };
  const jump = (y: number) => {
    const el = scrollRef.current;
    if (el) el.scrollTop = railToScroll(y, maxScroll, railH);
  };

  const thumbY = scrollToRail(scrollTop, maxScroll, railH);
  const current = monthAt(months, scrollTop);
  const hoverMonth = hoverY !== null ? monthAt(months, railToScroll(hoverY, maxScroll, railH)) : null;
  const showThumbLabel = (scrolling || dragging) && hoverY === null;

  return (
    <div
      className={dragging ? "timeline active dragging" : "timeline active"} ref={railRef}
      role="scrollbar" aria-orientation="vertical" aria-label="Zeitleiste"
      aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round((scrollTop / maxScroll) * 100)}
      aria-valuetext={current ? formatMonth(current) : undefined}
      onPointerDown={(ev) => {
        if (ev.button !== 0) return;
        ev.preventDefault();
        ev.currentTarget.setPointerCapture(ev.pointerId);
        setDragging(true);
        const y = railY(ev);
        setHoverY(y);
        jump(y);
      }}
      onPointerMove={(ev) => {
        const y = railY(ev);
        setHoverY(y);
        if (dragging) jump(y);
      }}
      onPointerUp={(ev) => {
        ev.currentTarget.releasePointerCapture(ev.pointerId);
        setDragging(false);
      }}
      onPointerCancel={() => setDragging(false)}
      onPointerLeave={() => !dragging && setHoverY(null)}
      onWheel={(ev) => {
        const el = scrollRef.current;
        if (el) el.scrollTop += ev.deltaY;
      }}
    >
      <div className="tl-track" style={{ top: INSET, height: railH }}>
        {marks.dots.map((d) => (
          <span key={d.month} className="tl-dot" style={{ top: d.y }} />
        ))}
        {marks.years.map((y) => (
          <span key={y.year} className="tl-year" style={{ top: y.y }}>{y.year}</span>
        ))}
        <span className="tl-thumb" style={{ top: thumbY }}>
          {showThumbLabel && current && <span className="tl-label">{formatMonth(current)}</span>}
        </span>
        {hoverY !== null && (
          <span className="tl-hover" style={{ top: hoverY }}>
            {hoverMonth && <span className="tl-label">{formatMonth(hoverMonth)}</span>}
          </span>
        )}
      </div>
    </div>
  );
}
