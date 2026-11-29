import { useState } from "react";
import type { DeviceInfo } from "../types";
import { type ConnectionView, deviceHint, deviceLabel, isReady, stateText } from "../lib/connection";

const BREW = "brew install android-platform-tools";

interface Props {
  view: Exclude<ConnectionView, { screen: "library" }>;
  onPick: (serial: string) => void;
  onPickAdb: () => void;
  onRetry: () => void;
}

/** Full-window guide while no phone library can be shown: adb missing, searching, waiting for
 * authorization, or choosing between several phones. */
export function ConnectScreen({ view, onPick, onPickAdb, onRetry }: Props) {
  return (
    <div className="connect">
      <div className="connect-inner">
        {view.screen === "adb-missing" ? (
          <AdbMissing error={view.error} notFound={view.notFound} onPickAdb={onPickAdb} onRetry={onRetry} />
        ) : view.screen === "pick" ? (
          <Chooser devices={view.devices} onPick={onPick} />
        ) : (
          <Guide devices={view.screen === "waiting" ? view.devices : []} />
        )}
      </div>
    </div>
  );
}

function Chip({ tone, pulse, children }: { tone: "ok" | "off" | "wait" | "bad"; pulse?: boolean; children: string }) {
  return (
    <span className={`chip chip-${tone}`} role="status">
      <span className={pulse ? "dot pulse" : "dot"} aria-hidden="true" />
      {children}
    </span>
  );
}

function Guide({ devices }: { devices: DeviceInfo[] }) {
  const waiting = devices.length > 0;
  return (
    <>
      {waiting ? (
        <Chip tone="wait" pulse>{devices.length === 1 ? "Handy gefunden" : `${devices.length} Geräte gefunden`}</Chip>
      ) : (
        <Chip tone="off" pulse>Suche nach Handy …</Chip>
      )}
      {waiting ? (
        <div className="device-cards">
          {devices.map((d) => <StateCard key={d.serial} device={d} />)}
        </div>
      ) : (
        <>
          <PhoneCableArt />
          <h1 className="connect-title">Handy verbinden</h1>
          <p className="connect-lead">So verbindest du dein Android-Handy mit pxlbldr:</p>
        </>
      )}
      <ol className="steps">
        <li>
          <strong>Entwickleroptionen aktivieren</strong>
          <span>Einstellungen → Über das Telefon → 7× auf „Build-Nummer“ tippen</span>
        </li>
        <li>
          <strong>USB-Debugging einschalten</strong>
          <span>Einstellungen → System → Entwickleroptionen</span>
        </li>
        <li>
          <strong>Per USB-Kabel verbinden</strong>
          <span>Ein bestimmter USB-Modus (z. B. „Dateiübertragung“) ist nicht nötig.</span>
        </li>
        <li>
          <strong>Am Handy „USB-Debugging zulassen“ bestätigen</strong>
          <span>Am besten „Immer von diesem Computer zulassen“ ankreuzen.</span>
        </li>
      </ol>
    </>
  );
}

function StateCard({ device }: { device: DeviceInfo }) {
  const { title, hint } = deviceHint(device);
  const unauthorized = device.state === "unauthorized";
  return (
    <div className={`state-card state-${unauthorized ? "wait" : "bad"}`}>
      {unauthorized ? <AllowDialogArt /> : <CableArt />}
      <div className="state-text">
        <strong>{title}</strong>
        <span>{hint}</span>
        <span className="serial">{device.serial}</span>
      </div>
    </div>
  );
}

function Chooser({ devices, onPick }: { devices: DeviceInfo[]; onPick: (serial: string) => void }) {
  const n = devices.filter(isReady).length;
  return (
    <>
      <Chip tone="ok">{`${n} Handys verbunden`}</Chip>
      <h1 className="connect-title">Welches Handy möchtest du öffnen?</h1>
      <div className="device-cards">
        {devices.map((d) => {
          const ready = isReady(d);
          return (
            <button
              key={d.serial} type="button" className="device-card" disabled={!ready}
              onClick={() => onPick(d.serial)} title={ready ? "Mediathek öffnen" : deviceHint(d).hint}
            >
              <PhoneIcon />
              <span className="device-card-text">
                <strong className="ellipsis">{deviceLabel(d)}</strong>
                <span className="serial">{d.serial}</span>
              </span>
              <span className={`chip chip-${ready ? "ok" : d.state === "unauthorized" ? "wait" : "bad"}`}>
                <span className="dot" aria-hidden="true" />{stateText(d.state)}
              </span>
            </button>
          );
        })}
      </div>
    </>
  );
}

function AdbMissing({ error, notFound, onPickAdb, onRetry }: {
  error: string; notFound: boolean; onPickAdb: () => void; onRetry: () => void;
}) {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(BREW);
      setCopied(true);
      setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };
  return (
    <>
      <Chip tone="bad">{notFound ? "Kein Zugriff auf das Handy" : "Verbindungsfehler"}</Chip>
      <PhoneCableArt />
      {notFound ? (
        <>
          <h1 className="connect-title">adb wird benötigt</h1>
          <p className="connect-lead">
            pxlbldr kann das Handy auf diesem Mac nicht direkt über USB ansprechen und findet auch
            kein <code>adb</code> (Android Platform-Tools). Installiere es im Terminal mit Homebrew:
          </p>
          <div className="command">
            <code>{BREW}</code>
            <button type="button" onClick={copy} title="In die Zwischenablage kopieren">
              {copied ? "Kopiert ✓" : "Kopieren"}
            </button>
          </div>
          <p className="connect-lead muted">Oder gib das <code>adb</code>-Programm direkt an, falls es woanders liegt.</p>
        </>
      ) : (
        <>
          <h1 className="connect-title">Handy antwortet nicht</h1>
          <p className="connect-lead">
            Die Geräteliste konnte nicht gelesen werden. Stecke das Kabel neu an und prüfe erneut.
          </p>
        </>
      )}
      <div className="connect-actions">
        {notFound && <button type="button" onClick={onPickAdb}>adb auswählen …</button>}
        <button type="button" className="primary" onClick={onRetry}>Erneut prüfen</button>
      </div>
      {!notFound && <p className="connect-error">{error}</p>}
    </>
  );
}

// --- Illustrations (inline SVG, colors from CSS variables via currentColor / classes) ---

function PhoneCableArt() {
  return (
    <svg className="art" viewBox="0 0 240 120" width="240" height="120" aria-hidden="true">
      {/* Laptop */}
      <rect x="128" y="22" width="96" height="62" rx="6" className="art-fill" />
      <rect x="128" y="22" width="96" height="62" rx="6" className="art-line" />
      <rect x="136" y="30" width="80" height="46" rx="2" className="art-screen" />
      <path d="M116 88h120l-6 8H122z" className="art-fill art-line" />
      {/* Cable */}
      <path d="M58 104c0 10 20 12 40 6s30-20 30-30" className="art-cable" />
      <rect x="124" y="74" width="8" height="10" rx="2" className="art-plug" />
      {/* Phone */}
      <rect x="34" y="12" width="48" height="88" rx="9" className="art-fill" />
      <rect x="34" y="12" width="48" height="88" rx="9" className="art-line" />
      <rect x="39" y="22" width="38" height="66" rx="3" className="art-screen" />
      <circle cx="58" cy="17" r="1.6" className="art-dot" />
      <rect x="53" y="99" width="10" height="6" rx="2" className="art-plug" />
      {/* Photos on the phone screen */}
      <rect x="43" y="27" width="14" height="14" rx="2" className="art-photo" />
      <rect x="59" y="27" width="14" height="14" rx="2" className="art-photo" />
      <rect x="43" y="43" width="14" height="14" rx="2" className="art-photo" />
      <rect x="59" y="43" width="14" height="14" rx="2" className="art-photo" />
    </svg>
  );
}

function AllowDialogArt() {
  return (
    <svg className="art art-small" viewBox="0 0 64 100" width="56" height="88" aria-hidden="true">
      <rect x="4" y="2" width="56" height="96" rx="10" className="art-fill" />
      <rect x="4" y="2" width="56" height="96" rx="10" className="art-line" />
      <rect x="9" y="12" width="46" height="76" rx="3" className="art-screen" />
      <rect x="12" y="36" width="40" height="30" rx="4" className="art-dialog" />
      <rect x="16" y="41" width="26" height="3" rx="1.5" className="art-text" />
      <rect x="16" y="47" width="32" height="2.5" rx="1.25" className="art-text muted" />
      <rect x="34" y="56" width="14" height="6" rx="3" className="art-allow" />
    </svg>
  );
}

function CableArt() {
  return (
    <svg className="art art-small" viewBox="0 0 64 100" width="56" height="88" aria-hidden="true">
      <rect x="10" y="2" width="44" height="76" rx="8" className="art-fill" />
      <rect x="10" y="2" width="44" height="76" rx="8" className="art-line" />
      <rect x="14" y="10" width="36" height="60" rx="3" className="art-screen" />
      <rect x="27" y="77" width="10" height="5" rx="1.5" className="art-plug" />
      <path d="M32 90v8" className="art-cable" />
      <rect x="27" y="86" width="10" height="5" rx="1.5" className="art-plug" />
    </svg>
  );
}

export function PhoneIcon() {
  return (
    <svg viewBox="0 0 20 20" width="20" height="20" aria-hidden="true" className="phone-icon">
      <rect x="5.5" y="2" width="9" height="16" rx="2" fill="none" stroke="currentColor" strokeWidth="1.5" />
      <path d="M8.5 15.5h3" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" />
    </svg>
  );
}
