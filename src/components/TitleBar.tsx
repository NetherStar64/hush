import { ChevronLeft, ChevronRight, Search } from "lucide-react";
import { useNavigate } from "react-router-dom";

import styles from "../styles/layout.module.css";
import { WindowControls } from "./ui/WindowControls";

const IS_MAC =
  typeof navigator !== "undefined" &&
  /Mac|iPhone|iPad/.test(navigator.platform || "");

/** Borderless window titlebar: history controls, global search, window buttons. */
export function TitleBar() {
  const navigate = useNavigate();

  return (
    <header className={styles.titleBar} data-tauri-drag-region>
      <div className={styles.titleNav}>
        <button
          type="button"
          className={styles.titleNavBtn}
          onClick={() => navigate(-1)}
          aria-label="Go back"
          title="Go back"
        >
          <ChevronLeft size={19} />
        </button>
        <button
          type="button"
          className={styles.titleNavBtn}
          onClick={() => navigate(1)}
          aria-label="Go forward"
          title="Go forward"
        >
          <ChevronRight size={19} />
        </button>
      </div>

      <button
        type="button"
        className={styles.titleSearch}
        onClick={() =>
          window.dispatchEvent(new CustomEvent("hush://open-command-palette"))
        }
        aria-label="Search your library"
      >
        <Search size={15} />
        <span className={styles.titleSearchLabel}>Search your library</span>
        <span className={styles.titleSearchKbd}>{IS_MAC ? "⌘K" : "Ctrl K"}</span>
      </button>

      <div className={styles.titleDrag} data-tauri-drag-region />
      <WindowControls />
    </header>
  );
}
