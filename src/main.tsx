import { getCurrentWindow } from "@tauri-apps/api/window";
import ReactDOM from "react-dom/client";

import "@fontsource-variable/montserrat";
import "./styles/tokens.css";
import "./styles/global.css";

import App from "./App";
import { MiniApp } from "./MiniApp";

const rootElement = document.getElementById("root");
if (!rootElement) throw new Error("Missing #root element");

function isMiniWindow(): boolean {
  if (window.location.hash.startsWith("#/mini")) return true;
  try {
    return getCurrentWindow().label === "mini";
  } catch {
    return false;
  }
}

ReactDOM.createRoot(rootElement).render(
  isMiniWindow() ? <MiniApp /> : <App />,
);
