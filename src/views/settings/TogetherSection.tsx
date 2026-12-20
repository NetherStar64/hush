import { Handshake } from "lucide-react";

import { Switch } from "../../components/ui/Switch";
import type { SettingsForm } from "../../lib/types";
import ui from "../../styles/ui.module.css";
import styles from "../../styles/settings.module.css";

interface TogetherSectionProps {
  form: SettingsForm;
  update: (patch: Partial<SettingsForm>) => void;
}

function isInsecureRemoteRelay(url: string): boolean {
  const trimmed = url.trim().toLowerCase();
  if (!trimmed.startsWith("ws://") && !trimmed.startsWith("http://")) {
    return false;
  }
  try {
    const parsed = new URL(trimmed.replace(/^ws:/, "http:"));
    const host = parsed.hostname.replace(/^\[|\]$/g, "");
    return host !== "localhost" && host !== "127.0.0.1" && host !== "::1";
  } catch {
    return false;
  }
}

export function TogetherSection({ form, update }: TogetherSectionProps) {
  const hasToken =
    form.hasSessionRelayToken || form.sessionRelayToken.trim() !== "";
  const insecureWithToken =
    hasToken && isInsecureRemoteRelay(form.sessionRelayUrl);

  return (
    <div className={styles.stack}>
      <div className={styles.grid2}>
        <div className={ui.field}>
          <label className={ui.label} htmlFor="session-name">
            Display name
          </label>
          <input
            id="session-name"
            className={ui.input}
            value={form.sessionName}
            onChange={(event) => update({ sessionName: event.target.value })}
            placeholder={form.username || "Listener"}
            spellCheck={false}
          />
        </div>
        <div className={ui.field}>
          <label className={ui.label} htmlFor="session-relay">
            Relay URL
          </label>
          <input
            id="session-relay"
            className={ui.input}
            value={form.sessionRelayUrl}
            onChange={(event) =>
              update({ sessionRelayUrl: event.target.value })
            }
            placeholder="ws://127.0.0.1:8787"
            spellCheck={false}
          />
        </div>
      </div>

      <div className={ui.field}>
        <label className={ui.label} htmlFor="session-relay-token">
          Relay token (optional)
        </label>
        <input
          id="session-relay-token"
          type="password"
          className={ui.input}
          value={form.sessionRelayToken}
          onChange={(event) =>
            update({ sessionRelayToken: event.target.value })
          }
          placeholder={
            form.hasSessionRelayToken
              ? "Saved in keyring — leave blank to keep"
              : "Matches HUSH_SYNC_TOKEN on your relay"
          }
          autoComplete="off"
          spellCheck={false}
        />
        {insecureWithToken && (
          <div
            className={styles.rowHint}
            style={{ color: "var(--danger, #f87171)" }}
          >
            Warning: this relay URL is not encrypted (<code>ws://</code>). Use{" "}
            <code>wss://</code> behind TLS so your token isn&rsquo;t sent in
            plaintext.
          </div>
        )}
      </div>

      <div className={styles.rowBetween}>
        <div>
          <div className={styles.rowLabel}>Private session</div>
          <div className={styles.rowHint}>
            Hide your listening activity so others on your server cannot join
            without a session code. On by default; turn it off to appear in the
            relay&rsquo;s public listener list.
          </div>
        </div>
        <Switch
          checked={Boolean(form.sessionPrivate)}
          onChange={(value) => update({ sessionPrivate: value })}
          label="Private session"
        />
      </div>

      <p className={styles.help} style={{ marginTop: 14 }}>
        Run <code>hush-sync</code> (see <code>hush-sync/README.md</code>) and
        use <code>wss://</code> behind TLS for remote friends.
      </p>
    </div>
  );
}

export function TogetherIcon() {
  return <Handshake size={18} />;
}
