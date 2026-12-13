import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { api } from "./ipc";

export type EcoModePreference = "auto" | "on" | "off";

const ECO_STORAGE_KEY = "hush.ecoMode";

interface BatteryManagerLike extends EventTarget {
  charging: boolean;
  chargingTime: number;
  dischargingTime: number;
  level: number;
  addEventListener(type: string, listener: () => void): void;
  removeEventListener(type: string, listener: () => void): void;
}

type NavigatorWithBattery = Navigator & {
  getBattery?: () => Promise<BatteryManagerLike>;
};

let windowVisible =
  typeof document === "undefined" ? true : document.visibilityState === "visible";
let lastReportedVisible: boolean | null = null;
const visibilityListeners = new Set<() => void>();
let visibilityInitialized = false;

let spectrumConsumers = 0;
let lastReportedSpectrum: boolean | null = null;

let ecoPreference: EcoModePreference = loadEcoPreference();
let onBattery = false;
const ecoListeners = new Set<() => void>();
let batteryInitialized = false;

function loadEcoPreference(): EcoModePreference {
  if (typeof window === "undefined") return "auto";
  try {
    const raw = window.localStorage.getItem(ECO_STORAGE_KEY);
    if (raw === "auto" || raw === "on" || raw === "off") return raw;
  } catch {
    // Ignore storage errors
  }
  return "auto";
}

function reportUiVisible(visible: boolean) {
  if (lastReportedVisible === visible) return;
  lastReportedVisible = visible;
  void api.playerSetUiVisible(visible).catch(() => {});
}

function setWindowVisible(next: boolean) {
  if (windowVisible !== next) {
    windowVisible = next;
    for (const listener of visibilityListeners) {
      listener();
    }
  }
  reportUiVisible(next);
}

function initVisibilityTracking() {
  if (visibilityInitialized || typeof window === "undefined") return;
  visibilityInitialized = true;

  let tauriWindow: ReturnType<typeof getCurrentWindow> | null = null;
  try {
    tauriWindow = getCurrentWindow();
  } catch {
    tauriWindow = null;
  }

  let checkSeq = 0;
  const syncVisibility = () => {
    const docVisible = document.visibilityState === "visible";
    if (!docVisible) {
      setWindowVisible(false);
      return;
    }
    if (!tauriWindow) {
      setWindowVisible(true);
      return;
    }
    const seq = ++checkSeq;
    void Promise.all([
      tauriWindow.isVisible().catch(() => true),
      tauriWindow.isMinimized().catch(() => false),
    ]).then(([visible, minimized]) => {
      if (seq !== checkSeq) return;
      setWindowVisible(
        document.visibilityState === "visible" && visible && !minimized,
      );
    });
  };

  document.addEventListener("visibilitychange", syncVisibility);
  window.addEventListener("focus", syncVisibility);
  window.addEventListener("blur", syncVisibility);
  window.addEventListener("resize", syncVisibility);

  if (tauriWindow) {
    void tauriWindow.onFocusChanged(syncVisibility).catch(() => {});
    void tauriWindow.onResized(syncVisibility).catch(() => {});
  }

  syncVisibility();
}

export function isWindowVisible(): boolean {
  initVisibilityTracking();
  return windowVisible;
}

export function subscribeWindowVisible(listener: () => void): () => void {
  initVisibilityTracking();
  visibilityListeners.add(listener);
  return () => {
    visibilityListeners.delete(listener);
  };
}

/**
 * Tracks whether the current Hush window is actually visible (not hidden to
 * tray and not minimized). Unlike `useWindowInFocus()`, stays `true` when the
 * window is merely unfocused on a second monitor.
 */
export function useWindowVisible(): boolean {
  const [visible, setVisible] = useState<boolean>(() => isWindowVisible());

  useEffect(() => {
    setVisible(isWindowVisible());
    return subscribeWindowVisible(() => {
      setVisible(windowVisible);
    });
  }, []);

  return visible;
}

function syncSpectrumEnabled() {
  const enabled = spectrumConsumers > 0;
  if (lastReportedSpectrum === enabled) return;
  lastReportedSpectrum = enabled;
  void api.playerSetSpectrumEnabled(enabled).catch(() => {});
}

export function acquireSpectrum(): () => void {
  spectrumConsumers += 1;
  syncSpectrumEnabled();
  let released = false;
  return () => {
    if (released) return;
    released = true;
    spectrumConsumers = Math.max(0, spectrumConsumers - 1);
    syncSpectrumEnabled();
  };
}

/**
 * Declares that a visible UI component needs live `player://spectrum` data.
 * When no component needs spectrum data, the Rust GStreamer pipeline drops
 * buffers before the 512-band FFT and stops emitting 25 Hz IPC events.
 */
export function useSpectrumDemand(active: boolean): void {
  useEffect(() => {
    if (!active) return;
    return acquireSpectrum();
  }, [active]);
}

function applyEcoDataset() {
  if (typeof document === "undefined") return;
  const active = isEcoMode();
  if (active) {
    document.documentElement.dataset.ecoMode = "true";
  } else {
    delete document.documentElement.dataset.ecoMode;
  }
}

function notifyEcoListeners() {
  applyEcoDataset();
  for (const listener of ecoListeners) {
    listener();
  }
}

function initBatteryTracking() {
  if (batteryInitialized || typeof navigator === "undefined") return;
  batteryInitialized = true;
  applyEcoDataset();

  const nav = navigator as NavigatorWithBattery;
  if (typeof window !== "undefined") {
    window.addEventListener("storage", (event) => {
      if (event.key !== ECO_STORAGE_KEY) return;
      const next = loadEcoPreference();
      if (next !== ecoPreference) {
        ecoPreference = next;
        notifyEcoListeners();
      }
    });
  }
  if (typeof nav.getBattery !== "function") return;

  void nav
    .getBattery()
    .then((battery) => {
      const update = () => {
        // Require finite dischargingTime when not charging so laptops held at
        // an AC charge-limit cap (e.g. 80% conservation mode) stay off Eco Mode.
        const nextOnBattery =
          !battery.charging && Number.isFinite(battery.dischargingTime);
        if (nextOnBattery !== onBattery) {
          onBattery = nextOnBattery;
          notifyEcoListeners();
        }
      };
      update();
      battery.addEventListener("chargingchange", update);
      battery.addEventListener("dischargingtimechange", update);
    })
    .catch(() => {});
}

export function getEcoModePreference(): EcoModePreference {
  return ecoPreference;
}

export function setEcoModePreference(next: EcoModePreference) {
  if (ecoPreference === next) return;
  ecoPreference = next;
  if (typeof window !== "undefined") {
    try {
      window.localStorage.setItem(ECO_STORAGE_KEY, next);
    } catch {
      // Ignore storage errors
    }
  }
  notifyEcoListeners();
}

export function useEcoModePreference(): [
  EcoModePreference,
  (next: EcoModePreference) => void,
] {
  const [pref, setPref] = useState<EcoModePreference>(() => {
    initBatteryTracking();
    return ecoPreference;
  });

  useEffect(() => {
    initBatteryTracking();
    setPref(ecoPreference);
    const listener = () => setPref(ecoPreference);
    ecoListeners.add(listener);
    return () => {
      ecoListeners.delete(listener);
    };
  }, []);

  return [pref, setEcoModePreference];
}

export function isEcoMode(): boolean {
  if (ecoPreference === "on") return true;
  if (ecoPreference === "off") return false;
  return onBattery;
}

export function useEcoMode(): boolean {
  const [eco, setEco] = useState<boolean>(() => {
    initBatteryTracking();
    return isEcoMode();
  });

  useEffect(() => {
    initBatteryTracking();
    setEco(isEcoMode());
    const listener = () => setEco(isEcoMode());
    ecoListeners.add(listener);
    return () => {
      ecoListeners.delete(listener);
    };
  }, []);

  return eco;
}

/** Initialize visibility + battery tracking once at app startup. */
export function initPowerManagement() {
  initVisibilityTracking();
  initBatteryTracking();
}
