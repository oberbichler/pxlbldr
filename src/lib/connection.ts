// Pure connection model: which screen to show for the current adb device list, which phone to
// load, and what the banner / sidebar indicator say. No React, no I/O.
import type { DeviceInfo } from "../types";

/**
 * How the phone is reached: an already running adb server, adb directly over USB (no adb
 * installed needed), or one adb process per call (fallback).
 */
export type Transport = "adb-server" | "usb" | "adb-cli";

/** German label for the sidebar footer ("Verbunden über …"). */
export function transportLabel(t: Transport): string {
  if (t === "usb") return "USB (ohne adb)";
  return t === "adb-server" ? "adb-Dienst" : "adb";
}

/** The phone whose library is currently loaded (kept while it is disconnected). */
export interface LoadedPhone {
  serial: string;
  /** Display name remembered from the last listing (the device may be gone now). */
  label: string;
}

export type Tone = "ok" | "off" | "wait";

export interface Indicator {
  tone: Tone;
  text: string;
}

export type ConnectionView =
  /**
   * Listing failed (twice in a row) and no library is loaded. `notFound`: neither direct USB
   * nor an adb program is available.
   */
  | { screen: "adb-missing"; error: string; notFound: boolean }
  /** Listing works (USB or adb), no phone listed at all. */
  | { screen: "searching" }
  /** Phones listed, none ready (unauthorized / offline / other). */
  | { screen: "waiting"; devices: DeviceInfo[] }
  /** Several ready phones and nothing chosen or remembered. */
  | { screen: "pick"; devices: DeviceInfo[] }
  /**
   * Library of `serial`. `connected` false = the loaded phone is gone or not ready: grid stays
   * (dimmed), actions are disabled, `banner` explains; `others` are ready phones to switch to.
   */
  | {
      screen: "library";
      serial: string;
      label: string;
      connected: boolean;
      banner: string | null;
      others: DeviceInfo[];
    };

/** `Pixel 8`; devices without a model (often unauthorized ones): `Android-Gerät (<serial>)`. */
export function deviceLabel(d: DeviceInfo): string {
  return d.model ? d.model.replace(/_/g, " ") : `Android-Gerät (${d.serial})`;
}

export const isReady = (d: DeviceInfo | undefined): boolean => d?.state === "device";

/** Marker of the backend's "adb not found" message (`ADB_NOT_FOUND` in commands.rs). */
const ADB_NOT_FOUND_PREFIX = "adb wurde nicht gefunden";

/** German state name for chips. */
export function stateText(state: string): string {
  if (state === "device") return "Bereit";
  if (state === "unauthorized") return "Wartet auf Freigabe";
  if (state === "offline") return "Verbindung gestört";
  return state;
}

/** Card title + hint for a phone that is listed but not ready. */
export function deviceHint(d: DeviceInfo): { title: string; hint: string } {
  const name = deviceLabel(d);
  if (d.state === "unauthorized") {
    return { title: `${name} wartet auf Freigabe`, hint: "Entsperre das Handy und tippe auf „Zulassen“." };
  }
  if (d.state === "offline") {
    return { title: `${name}: Verbindung gestört`, hint: "Kabel ab- und wieder anstecken." };
  }
  if (d.state === "device") return { title: name, hint: "Bereit" };
  return {
    title: `${name}: ${d.state}`,
    hint: "Das Handy ist nicht bereit. Starte es normal (nicht im Recovery-/Bootloader-Modus) und stecke das Kabel neu an.",
  };
}

/**
 * Decides the screen.
 *
 * - `chosen`: serial the user explicitly picked in this session (device menu / chooser).
 * - `remembered`: last used serial from a previous session (localStorage).
 * - `loaded`: phone whose library is loaded right now.
 *
 * Rules: a loaded library is never dropped because its phone went away — the grid is dimmed with
 * a banner until the same serial is ready again. Switching to a different phone only happens when
 * the user picks it (never automatically while a library is loaded), because MediaStore ids are
 * per phone and the selection must then be dropped. Without a loaded library: chosen (if ready)
 * → remembered (if ready) → the only ready phone → chooser.
 */
export function connectionView(
  devices: DeviceInfo[],
  error: string | null,
  chosen: string | null,
  remembered: string | null,
  loaded: LoadedPhone | null,
): ConnectionView {
  const list = error ? [] : devices;
  const ready = list.filter(isReady);
  const find = (s: string | null) => (s ? list.find((d) => d.serial === s) : undefined);
  const library = (d: DeviceInfo): ConnectionView => ({
    screen: "library", serial: d.serial, label: deviceLabel(d), connected: true, banner: null,
    others: ready.filter((o) => o.serial !== d.serial),
  });

  const chosenDev = readyOrNone(find(chosen));
  if (loaded) {
    // An explicit pick of another ready phone wins; otherwise stay with the loaded one.
    if (chosenDev && chosenDev.serial !== loaded.serial) return library(chosenDev);
    const cur = find(loaded.serial);
    if (isReady(cur)) return library(cur!);
    const label = cur ? deviceLabel(cur) : loaded.label;
    const banner = cur?.state === "unauthorized"
      ? `${label} wartet auf Freigabe – Handy entsperren und „Zulassen“ tippen.`
      : `Verbindung zum ${label} getrennt – bitte wieder anschließen.`;
    return {
      screen: "library", serial: loaded.serial, label, connected: false, banner,
      others: ready.filter((o) => o.serial !== loaded.serial),
    };
  }

  if (error) return { screen: "adb-missing", error, notFound: error.startsWith(ADB_NOT_FOUND_PREFIX) };
  if (chosenDev) return library(chosenDev);
  const rememberedDev = readyOrNone(find(remembered));
  if (rememberedDev) return library(rememberedDev);
  if (ready.length === 1) return library(ready[0]);
  if (ready.length > 1) return { screen: "pick", devices: list };
  if (list.length > 0) return { screen: "waiting", devices: list };
  return { screen: "searching" };
}

function readyOrNone(d: DeviceInfo | undefined): DeviceInfo | undefined {
  return isReady(d) ? d : undefined;
}

/** Serial whose library should be (re)loaded now: only a connected library view. */
export function liveSerial(view: ConnectionView): string | null {
  return view.screen === "library" && view.connected ? view.serial : null;
}

/** Sidebar footer: `Verbunden über adb-Dienst · Pixel 8` / `Wartet auf Freigabe` / `Getrennt`. */
export function indicator(view: ConnectionView, devices: DeviceInfo[], transport: Transport = "adb-cli"): Indicator {
  if (view.screen === "library") {
    if (view.connected) return { tone: "ok", text: `Verbunden über ${transportLabel(transport)} · ${view.label}` };
    const cur = devices.find((d) => d.serial === view.serial);
    if (cur?.state === "unauthorized") return { tone: "wait", text: "Wartet auf Freigabe" };
    return { tone: "off", text: "Getrennt" };
  }
  if (view.screen === "waiting" && view.devices.some((d) => d.state === "unauthorized")) {
    return { tone: "wait", text: "Wartet auf Freigabe" };
  }
  return { tone: "off", text: "Getrennt" };
}

const LAST_SERIAL_KEY = "pxlbldr.lastSerial.v1";

export function loadLastSerial(): string | null {
  try {
    return localStorage.getItem(LAST_SERIAL_KEY);
  } catch {
    return null;
  }
}

export function saveLastSerial(serial: string): void {
  try {
    localStorage.setItem(LAST_SERIAL_KEY, serial);
  } catch {
    // Storage unavailable: the phone is just not remembered.
  }
}
