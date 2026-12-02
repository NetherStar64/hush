import { useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";

import { usePresence } from "../../lib/usePresence";
import ui from "../../styles/ui.module.css";

const FOCUSABLE =
  'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])';

const openModalStack: symbol[] = [];

interface ModalProps {
  open: boolean;
  title: string;
  children: ReactNode;
  onClose: () => void;
  busy?: boolean;
  className?: string;
  overlayClassName?: string;
}

/**
 * Shared modal shell: rendered in a portal so it always sits above the player
 * bar, with focus trapping, Escape handling and focus restoration.
 */
export function Modal({
  open,
  title,
  children,
  onClose,
  busy = false,
  className = "",
  overlayClassName = "",
}: ModalProps) {
  const panelRef = useRef<HTMLDivElement>(null);
  const restoreRef = useRef<HTMLElement | null>(null);
  const onCloseRef = useRef(onClose);
  const busyRef = useRef(busy);
  onCloseRef.current = onClose;
  busyRef.current = busy;

  const { mounted, closing } = usePresence(open, 120);
  const cachedRef = useRef<{ title: string; children: ReactNode }>({
    title,
    children,
  });
  if (open) {
    cachedRef.current = { title, children };
  }
  const displayTitle = open ? title : cachedRef.current.title;
  const displayChildren = open ? children : cachedRef.current.children;

  useEffect(() => {
    if (!open) return;

    restoreRef.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;

    const focusTimer = window.setTimeout(() => {
      const panel = panelRef.current;
      if (!panel) return;
      const target =
        panel.querySelector<HTMLElement>("[data-autofocus]") ??
        panel.querySelector<HTMLElement>(FOCUSABLE) ??
        panel;
      target.focus();
    }, 0);

    const modalId = Symbol("modal");
    openModalStack.push(modalId);
    document.documentElement.dataset.modalOpen = "1";

    const onKeyDown = (event: KeyboardEvent) => {
      if (openModalStack[openModalStack.length - 1] !== modalId) return;
      const panel = panelRef.current;
      if (!panel) return;

      if (event.key === "Escape") {
        if (!busyRef.current) {
          event.preventDefault();
          event.stopPropagation();
          onCloseRef.current();
        }
        return;
      }

      if (event.key !== "Tab") return;

      const focusable = Array.from(
        panel.querySelectorAll<HTMLElement>(FOCUSABLE),
      ).filter((element) => !element.hasAttribute("disabled"));
      if (!focusable.length) {
        event.preventDefault();
        panel.focus();
        return;
      }

      const first = focusable[0];
      const last = focusable[focusable.length - 1];
      const active = document.activeElement;

      if (event.shiftKey) {
        if (active === first || !panel.contains(active)) {
          event.preventDefault();
          last.focus();
        }
      } else if (active === last || !panel.contains(active)) {
        event.preventDefault();
        first.focus();
      }
    };

    document.addEventListener("keydown", onKeyDown, true);
    return () => {
      const idx = openModalStack.lastIndexOf(modalId);
      if (idx !== -1) openModalStack.splice(idx, 1);
      if (openModalStack.length === 0) {
        delete document.documentElement.dataset.modalOpen;
      }
      window.clearTimeout(focusTimer);
      document.removeEventListener("keydown", onKeyDown, true);
      restoreRef.current?.focus?.();
    };
  }, [open]);

  if (!mounted) return null;

  return createPortal(
    <div
      className={`${ui.modalOverlay} ${
        closing ? ui.modalOverlayClosing : ""
      } ${overlayClassName}`.trim()}
      role="presentation"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !busy) onClose();
      }}
    >
      <div
        ref={panelRef}
        className={`${ui.modal} ${className}`.trim()}
        role="dialog"
        aria-modal="true"
        aria-label={displayTitle}
        tabIndex={-1}
      >
        {displayChildren}
      </div>
    </div>,
    document.body,
  );
}
