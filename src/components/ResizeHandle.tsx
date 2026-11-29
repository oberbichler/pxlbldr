import { useRef } from "react";

interface Props {
  width: number;
  onWidth: (w: number) => void;
}

/** Vertical drag handle on the sidebar's right edge. Double-click resets to the default width. */
export function ResizeHandle({ width, onWidth }: Props) {
  const start = useRef<{ x: number; w: number } | null>(null);

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    start.current = { x: e.clientX, w: width };
    e.currentTarget.setPointerCapture(e.pointerId);
    document.body.classList.add("resizing");
  };
  const onPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!start.current) return;
    onWidth(start.current.w + e.clientX - start.current.x);
  };
  const end = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!start.current) return;
    start.current = null;
    e.currentTarget.releasePointerCapture(e.pointerId);
    document.body.classList.remove("resizing");
  };

  return (
    <div
      className="resize-handle"
      role="separator"
      aria-orientation="vertical"
      aria-label="Seitenleiste verbreitern oder verschmälern"
      title="Ziehen zum Ändern der Breite · Doppelklick: Standard"
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={end}
      onPointerCancel={end}
      onDoubleClick={() => onWidth(230)}
    />
  );
}
