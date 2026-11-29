import { describe, expect, it } from "vitest";
import type { DeviceInfo } from "../types";
import { connectionView, deviceHint, deviceLabel, indicator, liveSerial, stateText } from "./connection";

const dev = (serial: string, state = "device", model: string | null = `Pixel_${serial}`): DeviceInfo => ({
  serial, state, model,
});
const ADB_MISSING = "adb wurde nicht gefunden. Bitte Android Platform-Tools installieren …";

describe("connectionView", () => {
  it("no device: searching", () => {
    const v = connectionView([], null, null, null, null);
    expect(v).toEqual({ screen: "searching" });
    expect(liveSerial(v)).toBeNull();
    expect(indicator(v, [])).toEqual({ tone: "off", text: "Getrennt" });
  });

  it("adb missing", () => {
    expect(connectionView([], ADB_MISSING, null, null, null)).toEqual({ screen: "adb-missing", error: ADB_MISSING, notFound: true });
    const other = connectionView([], "adb-Befehl fehlgeschlagen: x", null, null, null);
    expect(other).toMatchObject({ screen: "adb-missing", notFound: false });
  });

  it("one ready device is selected automatically", () => {
    const devices = [dev("A")];
    const v = connectionView(devices, null, null, null, null);
    expect(v).toMatchObject({ screen: "library", serial: "A", label: "Pixel A", connected: true, banner: null });
    expect(liveSerial(v)).toBe("A");
    expect(indicator(v, devices)).toEqual({ tone: "ok", text: "Verbunden über adb · Pixel A" });
    expect(indicator(v, devices, "adb-cli").text).toBe("Verbunden über adb · Pixel A");
    expect(indicator(v, devices, "adb-server").text).toBe("Verbunden über adb-Dienst · Pixel A");
    expect(indicator(v, devices, "usb").text).toBe("Verbunden über USB (ohne adb) · Pixel A");
  });

  it("one unauthorized device: waiting", () => {
    const devices = [dev("A", "unauthorized", null)];
    const v = connectionView(devices, null, null, null, null);
    expect(v).toEqual({ screen: "waiting", devices });
    expect(indicator(v, devices).tone).toBe("wait");
    expect(deviceHint(devices[0]).title).toBe("Android-Gerät (A) wartet auf Freigabe");
  });

  it("ready device wins over an unauthorized one", () => {
    const v = connectionView([dev("A", "unauthorized"), dev("B")], null, null, null, null);
    expect(v).toMatchObject({ screen: "library", serial: "B" });
  });

  it("two ready without remembered serial: chooser", () => {
    const devices = [dev("A"), dev("B")];
    expect(connectionView(devices, null, null, null, null)).toEqual({ screen: "pick", devices });
    expect(connectionView(devices, null, null, "gone", null).screen).toBe("pick");
  });

  it("two ready with remembered serial: remembered one", () => {
    const v = connectionView([dev("A"), dev("B")], null, null, "B", null);
    expect(v).toMatchObject({ screen: "library", serial: "B", others: [dev("A")] });
  });

  it("explicit choice beats remembered serial; a non-ready choice is ignored", () => {
    expect(connectionView([dev("A"), dev("B")], null, "A", "B", null)).toMatchObject({ serial: "A" });
    expect(connectionView([dev("A", "offline"), dev("B")], null, "A", null, null)).toMatchObject({ serial: "B" });
  });

  const loaded = { serial: "A", label: "Pixel A" };

  it("current phone disappears: keep library, dimmed with banner", () => {
    const v = connectionView([], null, null, "A", loaded);
    expect(v).toEqual({
      screen: "library", serial: "A", label: "Pixel A", connected: false,
      banner: "Verbindung zum Pixel A getrennt – bitte wieder anschließen.", others: [],
    });
    expect(liveSerial(v)).toBeNull();
    expect(indicator(v, [])).toEqual({ tone: "off", text: "Getrennt" });
  });

  it("adb failing while a library is loaded also keeps it", () => {
    const v = connectionView([dev("A")], "adb-Befehl fehlgeschlagen", null, null, loaded);
    expect(v).toMatchObject({ screen: "library", serial: "A", connected: false });
  });

  it("current phone listed but not ready: dimmed; unauthorized says so", () => {
    const off = connectionView([dev("A", "offline")], null, null, null, loaded);
    expect(off).toMatchObject({ connected: false, banner: expect.stringContaining("getrennt") });
    const devices = [dev("A", "unauthorized")];
    const un = connectionView(devices, null, null, null, loaded);
    expect(un).toMatchObject({ connected: false, banner: expect.stringContaining("wartet auf Freigabe") });
    expect(indicator(un, devices)).toEqual({ tone: "wait", text: "Wartet auf Freigabe" });
  });

  it("current phone returns: live again (same serial → reload, selection kept)", () => {
    const v = connectionView([dev("A")], null, null, null, loaded);
    expect(v).toMatchObject({ screen: "library", serial: "A", connected: true });
    expect(liveSerial(v)).toBe("A");
  });

  it("other phone appears: not switched automatically, offered instead", () => {
    const v = connectionView([dev("B")], null, null, null, loaded);
    expect(v).toMatchObject({ screen: "library", serial: "A", connected: false, others: [dev("B")] });
    expect(liveSerial(v)).toBeNull();
  });

  it("user picks the other phone: switch", () => {
    const v = connectionView([dev("B")], null, "B", null, loaded);
    expect(v).toMatchObject({ screen: "library", serial: "B", connected: true, others: [] });
    // While both are there, the loaded one stays unless another one is picked.
    expect(connectionView([dev("A"), dev("B")], null, null, "B", loaded)).toMatchObject({ serial: "A", connected: true });
    expect(connectionView([dev("A"), dev("B")], null, "A", null, loaded)).toMatchObject({ serial: "A", others: [dev("B")] });
  });
});

describe("labels", () => {
  it("deviceLabel", () => {
    expect(deviceLabel(dev("x", "device", "Pixel_8_Pro"))).toBe("Pixel 8 Pro");
    expect(deviceLabel(dev("x", "unauthorized", null))).toBe("Android-Gerät (x)");
  });
  it("hints per state", () => {
    expect(deviceHint(dev("x", "offline", "Pixel_8")).hint).toMatch(/Kabel ab- und wieder anstecken/);
    expect(deviceHint(dev("x", "recovery", "Pixel_8")).title).toBe("Pixel 8: recovery");
    expect(stateText("unauthorized")).toBe("Wartet auf Freigabe");
    expect(stateText("sideload")).toBe("sideload");
  });
});
