import { useEffect, useState } from "react";
import type { ReactNode } from "react";

import ui from "../../styles/ui.module.css";
import { Modal } from "./Modal";

function Dialog({
  open,
  title,
  busy = false,
  onClose,
  children,
}: {
  open: boolean;
  title: string;
  busy?: boolean;
  onClose: () => void;
  children: ReactNode;
}) {
  return (
    <Modal open={open} title={title} busy={busy} onClose={onClose}>
      <div className={ui.modalTitle}>{title}</div>
      {children}
    </Modal>
  );
}

export function PromptDialog({
  open,
  title,
  label,
  initialValue = "",
  placeholder,
  confirmLabel = "Save",
  busy = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  label: string;
  initialValue?: string;
  placeholder?: string;
  confirmLabel?: string;
  busy?: boolean;
  onConfirm: (value: string) => void;
  onCancel: () => void;
}) {
  const [value, setValue] = useState(initialValue);

  useEffect(() => {
    if (open) setValue(initialValue);
  }, [open, initialValue]);

  const submit = () => {
    const trimmed = value.trim();
    if (!trimmed || busy) return;
    onConfirm(trimmed);
  };

  return (
    <Dialog open={open} title={title} busy={busy} onClose={onCancel}>
      <label className={ui.label} htmlFor="hush-dialog-input">
        {label}
      </label>
      <input
        id="hush-dialog-input"
        className={ui.input}
        value={value}
        placeholder={placeholder}
        autoFocus
        spellCheck={false}
        onChange={(event) => setValue(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") {
            event.preventDefault();
            submit();
          }
        }}
      />
      <div className={ui.modalActions}>
        <button
          type="button"
          className={`${ui.button} ${ui.ghost}`}
          onClick={onCancel}
          disabled={busy}
        >
          Cancel
        </button>
        <button
          type="button"
          className={`${ui.button} ${ui.primary}`}
          onClick={submit}
          disabled={busy || !value.trim()}
        >
          {busy ? "Saving…" : confirmLabel}
        </button>
      </div>
    </Dialog>
  );
}

export function ConfirmDialog({
  open,
  title,
  message,
  confirmLabel = "Confirm",
  danger = false,
  busy = false,
  onConfirm,
  onCancel,
}: {
  open: boolean;
  title: string;
  message: string;
  confirmLabel?: string;
  danger?: boolean;
  busy?: boolean;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  return (
    <Dialog open={open} title={title} busy={busy} onClose={onCancel}>
      <p className={ui.modalMessage}>{message}</p>
      <div className={ui.modalActions}>
        <button
          type="button"
          className={`${ui.button} ${ui.ghost}`}
          onClick={onCancel}
          disabled={busy}
        >
          Cancel
        </button>
        <button
          type="button"
          className={`${ui.button} ${danger ? ui.danger : ui.primary}`}
          onClick={onConfirm}
          disabled={busy}
        >
          {busy ? "Working…" : confirmLabel}
        </button>
      </div>
    </Dialog>
  );
}
