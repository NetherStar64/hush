import { getCurrentWindow } from "@tauri-apps/api/window";
import ReactDOM from "react-dom/client";

import "@fontsource-variable/montserrat";
import "./styles/tokens.css";
import "./styles/global.css";

import App from "./App";
import { MiniApp } from "./MiniApp";
import { SpectrogramApp } from "./SpectrogramApp";

const rootElement = document.getElementById("root");
if (!rootElement) throw new Error("Missing #root element");

function windowKind(): "mini" | "spectrogram" | "main" {
  if (window.location.hash.startsWith("#/mini")) return "mini";
  if (window.location.hash.startsWith("#/spectrogram")) return "spectrogram";
  try {
    const label = getCurrentWindow().label;
    if (label === "mini") return "mini";
    if (label === "spectrogram") return "spectrogram";
  } catch {
    /* ignore outside Tauri */
  }
  return "main";
}

const kind = windowKind();
ReactDOM.createRoot(rootElement).render(
  kind === "mini" ? (
    <MiniApp />
  ) : kind === "spectrogram" ? (
    <SpectrogramApp />
  ) : (
    <App />
  ),
);
