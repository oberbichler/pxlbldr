import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { TemplatePreview, TemplateSample, TokenExample } from "../types";
import { templatePreview } from "../api";
import { errorText } from "../lib/format";
import { DEFAULT_TEMPLATE, PRESETS, insertToken, loadTemplate, saveTemplate, templateParts } from "../lib/template";

interface Props {
  /** Entries the examples are rendered for (empty ⇒ a typical camera photo). */
  samples: TemplateSample[];
  onClose: () => void;
}

const GROUPS: { key: TokenExample["group"]; title: string }[] = [
  { key: "date", title: "Aufnahmedatum" },
  { key: "file", title: "Datei" },
];

interface Tip {
  token: TokenExample;
  left: number;
  top: number;
}

/** App settings; today: the folder and file layout of exports (template like `%Y/%Y-%m-%d/%N`). */
export function SettingsDialog({ samples, onClose }: Props) {
  const [value, setValue] = useState(loadTemplate);
  const [preview, setPreview] = useState<TemplatePreview | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const [tip, setTip] = useState<Tip | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const mirrorRef = useRef<HTMLDivElement>(null);
  const dialogRef = useRef<HTMLDivElement>(null);
  const tipTimer = useRef(0);
  const caretRef = useRef<number | null>(null);

  // Render the template in Rust; only a valid template is stored (the last valid one stays).
  useEffect(() => {
    let alive = true;
    const t = window.setTimeout(() => {
      templatePreview(value, samples)
        .then((p) => {
          if (!alive) return;
          setPreview(p);
          setFailure(null);
          if (!p.error) saveTemplate(value);
        })
        .catch((e) => alive && setFailure(errorText(e)));
    }, 60);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [value, samples]);

  useEffect(() => {
    const onKey = (ev: KeyboardEvent) => {
      if (ev.key === "Escape") {
        ev.preventDefault();
        onClose();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);

  useEffect(() => () => clearTimeout(tipTimer.current), []);

  // After an insertion: restore focus and put the caret behind the new placeholder.
  useLayoutEffect(() => {
    const input = inputRef.current;
    if (input && caretRef.current !== null) {
      input.focus();
      input.setSelectionRange(caretRef.current, caretRef.current);
      caretRef.current = null;
    }
    syncScroll();
  }, [value]);

  const syncScroll = () => {
    if (mirrorRef.current && inputRef.current) mirrorRef.current.scrollLeft = inputRef.current.scrollLeft;
  };

  const insert = (token: string) => {
    const input = inputRef.current;
    const start = input?.selectionStart ?? value.length;
    const end = input?.selectionEnd ?? start;
    const next = insertToken(value, start, end, token);
    caretRef.current = next.caret;
    setValue(next.value);
  };

  const showTip = (token: TokenExample, el: HTMLElement) => {
    clearTimeout(tipTimer.current);
    tipTimer.current = window.setTimeout(() => {
      const box = dialogRef.current?.getBoundingClientRect();
      const r = el.getBoundingClientRect();
      if (!box) return;
      setTip({ token, left: Math.max(12, Math.min(r.left - box.left, box.width - 284)), top: r.top - box.top });
    }, 250);
  };
  const hideTip = () => {
    clearTimeout(tipTimer.current);
    setTip(null);
  };

  const error = failure ?? preview?.error ?? null;
  const tokens = preview?.tokens ?? [];
  const byToken = new Map(tokens.map((t) => [`%${t.token}`, t]));

  return (
    <div className="overlay" role="dialog" aria-modal="true" aria-label="Einstellungen" onMouseDown={(e) => {
      if (e.target === e.currentTarget) onClose();
    }}>
      <div className="dialog settings" ref={dialogRef}>
        <h2>Einstellungen</h2>

        <section className="tpl">
          <div className="tpl-head">
            <label htmlFor="tpl-input">Export: Ordner und Dateinamen</label>
            <button
              type="button" className="link" disabled={value === DEFAULT_TEMPLATE}
              onClick={() => { caretRef.current = DEFAULT_TEMPLATE.length; setValue(DEFAULT_TEMPLATE); }}
            >
              Zurücksetzen
            </button>
          </div>

          <div className={error ? "tpl-field invalid" : "tpl-field"}>
            <div className="tpl-mirror" ref={mirrorRef} aria-hidden="true">
              {templateParts(value).map((p, i) => (
                <span
                  key={i}
                  className={p.kind === "token" ? (byToken.has(p.text) ? "tpl-tok" : "tpl-tok bad") : p.kind === "sep" ? "tpl-sep" : undefined}
                >
                  {p.text}
                </span>
              ))}
              {"​"}
            </div>
            <input
              id="tpl-input" ref={inputRef} type="text" value={value}
              spellCheck={false} autoComplete="off" autoCorrect="off" autoCapitalize="off"
              aria-invalid={!!error} aria-describedby="tpl-out"
              onChange={(e) => setValue(e.target.value)}
              onScroll={syncScroll} onSelect={syncScroll} onKeyUp={syncScroll}
            />
          </div>

          <div id="tpl-out" className="tpl-out" aria-live="polite">
            {error ? (
              <p className="warning" role="alert">{error}</p>
            ) : (
              preview?.paths.map((p, i) => <ExamplePath key={i} path={p} />)
            )}
          </div>

          <div className="tpl-presets">
            <span className="muted">Vorlagen</span>
            {PRESETS.map((p) => (
              <button
                key={p.template} type="button" title={p.template}
                className={p.template === value ? "preset active" : "preset"}
                onClick={() => { caretRef.current = p.template.length; setValue(p.template); }}
              >
                {p.label}
              </button>
            ))}
          </div>

          {GROUPS.map((g) => (
            <div key={g.key} className="tpl-group">
              <h3>{g.title}</h3>
              <div className="tokens" onMouseLeave={hideTip}>
                {tokens.filter((t) => t.group === g.key).map((t) => (
                  <button
                    key={t.token} type="button" aria-label={`%${t.token}: ${t.label}, z. B. ${t.example}`}
                    onMouseDown={(e) => e.preventDefault() /* keep the caret in the field */}
                    onClick={() => insert(t.token)}
                    onMouseEnter={(e) => showTip(t, e.currentTarget)}
                    onFocus={(e) => showTip(t, e.currentTarget)} onBlur={hideTip}
                  >
                    <code>%{t.token}</code>
                    <span className="tok-ex">{t.example}</span>
                  </button>
                ))}
              </div>
            </div>
          ))}

          <p className="muted small">
            „/“ beginnt einen neuen Ordner. Die Dateiendung wird immer angehängt; gleiche Namen bekommen _1, _2, …
            Jeder Export landet in einem neuen Ordner „pxlbldr-Export …“.
          </p>
        </section>

        <div className="dialog-actions">
          <button className="primary" autoFocus onClick={onClose}>Fertig</button>
        </div>

        {tip && (
          <div className="token-tip" role="tooltip" style={{ left: tip.left, top: tip.top }}>
            <div className="tt-head">
              <code>%{tip.token.token}</code>
              <strong>{tip.token.label}</strong>
            </div>
            <div className="tt-example">Beispiel: <b>{tip.token.example}</b></div>
            {tip.token.hint && <div className="tt-text">{tip.token.hint}</div>}
            <div className="tt-hint">Klicken zum Einfügen</div>
          </div>
        )}
      </div>
    </div>
  );
}

/** `2026/2026-11-29/PXL_….jpg` with folders dimmed and a folder glyph between levels. */
function ExamplePath({ path }: { path: string }) {
  const parts = path.split("/");
  const file = parts.pop() ?? "";
  return (
    <div className="tpl-example" title={path}>
      <span className="tpl-root">pxlbldr-Export …/</span>
      {parts.map((d, i) => (
        <span key={i} className="tpl-dir">{d}/</span>
      ))}
      <b>{file}</b>
    </div>
  );
}
