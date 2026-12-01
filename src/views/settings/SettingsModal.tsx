import { X } from "lucide-react";
import type { ReactNode } from "react";

import ui from "../../styles/ui.module.css";
import { Modal } from "../../components/ui/Modal";
import styles from "../../styles/settings.module.css";

interface SettingsModalProps {
  open: boolean;
  title: string;
  icon: ReactNode;
  children: ReactNode;
  onClose: () => void;
  onSave: () => void;
  saveLabel?: string;
  saving?: boolean;
}

export function SettingsModal({
  open,
  title,
  icon,
  children,
  onClose,
  onSave,
  saveLabel = "Save",
  saving = false,
}: SettingsModalProps) {
  return (
    <Modal
      open={open}
      title={title}
      busy={saving}
      onClose={onClose}
      className={styles.settingsModal}
      overlayClassName={styles.settingsOverlay}
    >
      <div className={styles.modalHead}>
        <div className={styles.cardIcon}>{icon}</div>
        <div className={styles.modalTitle}>{title}</div>
        <button
          type="button"
          className={styles.modalClose}
          onClick={onClose}
          disabled={saving}
          aria-label="Close"
        >
          <X size={18} />
        </button>
      </div>

      <div className={styles.modalBody}>{children}</div>

      <div className={styles.modalFooter}>
        <button
          type="button"
          className={`${ui.button} ${ui.ghost}`}
          onClick={onClose}
          disabled={saving}
        >
          Cancel
        </button>
        <button
          type="button"
          className={`${ui.button} ${ui.primary}`}
          onClick={onSave}
          disabled={saving}
        >
          {saving ? "Saving…" : saveLabel}
        </button>
      </div>
    </Modal>
  );
}
