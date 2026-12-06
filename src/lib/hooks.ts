import { getCurrentWindow } from "@tauri-apps/api/window";
import { useEffect, useState } from "react";

import { isConfigured, useSettings } from "../store/settings";

/** True when a server URL + credentials are present. */
export function useConfigured(): boolean {
  return isConfigured(useSettings((state) => state.settings));
}

function readDocumentVisible(): boolean {
  return typeof document === "undefined" || document.visibilityState === "visible";
}

function readWindowFocused(): boolean {
  return typeof document === "undefined" || document.hasFocus();
}

/**
 * True when the app window is both visible (not hidden/minimized) and focused
 * in the foreground. Combines standard DOM visibility/focus events with Tauri's
 * native window focus listener so background/minimized/unfocused windows are
 * detected reliably.
 */
export function useWindowInFocus(): boolean {
  const [docVisible, setDocVisible] = useState(readDocumentVisible);
  const [winFocused, setWinFocused] = useState(readWindowFocused);

  useEffect(() => {
    const syncDoc = () => {
      setDocVisible(readDocumentVisible());
    };
    const onFocus = () => setWinFocused(true);
    const onBlur = () => setWinFocused(false);

    syncDoc();
    setWinFocused(readWindowFocused());

    document.addEventListener("visibilitychange", syncDoc);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);

    let disposed = false;
    let unlistenFocus: (() => void) | undefined;

    try {
      const appWindow = getCurrentWindow();
      Promise.all([
        appWindow.isFocused().catch(() => readWindowFocused()),
        appWindow.isVisible().catch(() => true),
        appWindow.isMinimized().catch(() => false),
      ])
        .then(([focused, visible, minimized]) => {
          if (disposed) return;
          setWinFocused(Boolean(focused));
          setDocVisible(Boolean(visible) && !minimized && readDocumentVisible());
        })
        .catch(() => {});

      appWindow
        .onFocusChanged(({ payload: focused }) => {
          if (disposed) return;
          setWinFocused(Boolean(focused));
          if (focused) {
            setDocVisible(readDocumentVisible());
          }
        })
        .then((fn) => {
          if (disposed) {
            fn();
          } else {
            unlistenFocus = fn;
          }
        })
        .catch(() => {});
    } catch {
      // Non-Tauri environment (e.g., browser dev / tests): DOM listeners suffice.
    }

    return () => {
      disposed = true;
      unlistenFocus?.();
      document.removeEventListener("visibilitychange", syncDoc);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, []);

  return docVisible && winFocused;
}
