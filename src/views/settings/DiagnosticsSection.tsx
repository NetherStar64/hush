import { AlertCircle, Check, LoaderCircle, RefreshCw } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

import { api } from "../../lib/ipc";
import type { AudioDevice, PlaybackDiagnostics } from "../../lib/types";
import { isConfigured, useSettings } from "../../store/settings";
import { usePlayer } from "../../store/player";
import { useUpdater } from "../../store/updater";
import ui from "../../styles/ui.module.css";
import styles from "../../styles/settings.module.css";
import diagnosticsStyles from "../../styles/diagnostics.module.css";

function CheckMark({ ok }: { ok: boolean }) {
  return ok ? (
    <Check size={15} aria-hidden="true" />
  ) : (
    <AlertCircle size={15} aria-hidden="true" />
  );
}

export function DiagnosticsSection() {
  const settings = useSettings((state) => state.settings);
  const connection = useSettings((state) => state.connection);
  const connectionError = useSettings((state) => state.connectionError);
  const checkConnection = useSettings((state) => state.checkConnection);
  const playerError = usePlayer((state) => state.error);
  const playbackStatus = usePlayer((state) => state.status);
  const currentVersion = useUpdater((state) => state.currentVersion);

  const [devices, setDevices] = useState<AudioDevice[]>([]);
  const [playback, setPlayback] = useState<PlaybackDiagnostics | null>(null);
  const [checkError, setCheckError] = useState<string | null>(null);
  const [checking, setChecking] = useState(false);
  const [checkedAt, setCheckedAt] = useState<Date | null>(null);

  const runChecks = useCallback(async () => {
    setChecking(true);
    setCheckError(null);
    const [deviceResult, playbackResult] = await Promise.allSettled([
      api.listAudioDevices(),
      api.playbackDiagnostics(),
    ]);
    if (isConfigured(settings)) await checkConnection();
    if (deviceResult.status === "fulfilled") {
      setDevices(deviceResult.value);
    } else {
      setCheckError(String(deviceResult.reason));
    }
    if (playbackResult.status === "fulfilled") {
      setPlayback(playbackResult.value);
    } else {
      setCheckError((previous) => previous ?? String(playbackResult.reason));
    }
    setCheckedAt(new Date());
    setChecking(false);
  }, [checkConnection, settings]);

  useEffect(() => {
    void runChecks();
  }, [runChecks]);

  const configured = isConfigured(settings);
  const connectionOk = connection === "ok";
  const selectedDevice = settings?.audioDevice
    ? devices.find((device) => device.id === settings.audioDevice)?.name ??
      `${settings.audioDevice} (not currently detected)`
    : "System default";

  return (
    <div className={styles.stack}>
      <div className={styles.rowBetween}>
        <div>
          <div className={styles.rowLabel}>Local diagnostics</div>
          <div className={styles.rowHint}>
            Diagnostics are not uploaded. A connection check contacts only your configured music server; credentials are not included in any report.
          </div>
        </div>
        <button
          type="button"
          className={`${ui.button} ${ui.ghost}`}
          onClick={() => void runChecks()}
          disabled={checking}
        >
          {checking ? <LoaderCircle size={14} className={diagnosticsStyles.spin} /> : <RefreshCw size={14} />}
          {checking ? "Checking…" : "Run checks"}
        </button>
      </div>

      {checkError ? (
        <div className={styles.statusError} role="alert">{checkError}</div>
      ) : null}

      <section className={diagnosticsStyles.group} aria-labelledby="diag-server-heading">
        <h3 id="diag-server-heading" className={styles.rowLabel}>Music server</h3>
        {!configured ? (
          <p className={styles.rowHint}>Not configured. Add a server in Settings → Music server.</p>
        ) : (
          <div className={`${diagnosticsStyles.result} ${connectionOk ? diagnosticsStyles.ok : connection === "error" ? diagnosticsStyles.bad : ""}`}>
            <CheckMark ok={connectionOk} />
            <div>
              <div className={styles.rowLabel}>
                {connection === "checking" ? "Checking connection…" : connectionOk ? "Connection successful" : connection === "error" ? "Connection failed" : "Connection not checked"}
              </div>
              {connectionError ? <div className={styles.rowHint}>{connectionError}</div> : null}
            </div>
          </div>
        )}
      </section>

      <section className={diagnosticsStyles.group} aria-labelledby="diag-playback-heading">
        <h3 id="diag-playback-heading" className={styles.rowLabel}>Audio playback</h3>
        <div className={diagnosticsStyles.result}>
          <CheckMark ok={playback?.gstreamerInitialized ?? false} />
          <span>{playback?.gstreamerInitialized ? "GStreamer initialized" : checking ? "Checking GStreamer…" : "GStreamer unavailable"}</span>
        </div>
        <div className={diagnosticsStyles.result}>
          <CheckMark ok={playback?.playbackPipelineAvailable ?? false} />
          <span>{playback?.playbackPipelineAvailable ? "Playback pipeline available" : "Playback pipeline missing"}</span>
        </div>
        <div className={diagnosticsStyles.result}>
          <CheckMark ok={playback?.audioSinkAvailable ?? false} />
          <span>{playback?.audioSinkAvailable ? "Audio output plugin available" : "No audio output plugin detected"}</span>
        </div>
        <div className={styles.rowHint}>Selected output: {selectedDevice}</div>
        <div className={styles.rowHint}>
          {devices.length
            ? `${devices.length} audio ${devices.length === 1 ? "device" : "devices"} detected: ${devices.map((device) => device.name).join(", ")}`
            : "No audio devices were enumerated. The system default may still be available."}
        </div>
        {playback?.codecs.length ? (
          <ul className={diagnosticsStyles.codecList} aria-label="Audio decoder availability">
            {playback.codecs.map((codec) => (
              <li key={codec.format} className={codec.available ? diagnosticsStyles.ok : diagnosticsStyles.bad}>
                <CheckMark ok={codec.available} />
                <span>{codec.format}: {codec.available ? "decoder found" : "decoder not found"}</span>
              </li>
            ))}
          </ul>
        ) : null}
        {!playback?.gstreamerInitialized ? (
          <p className={styles.rowHint}>On Linux, install your distribution’s GStreamer base, good, bad, ugly, and libav plugins, then restart hush.</p>
        ) : null}
      </section>

      <section className={diagnosticsStyles.group} aria-labelledby="diag-app-heading">
        <h3 id="diag-app-heading" className={styles.rowLabel}>Application</h3>
        <div className={styles.rowHint}>Version: {currentVersion ?? "Unknown"}</div>
        <div className={styles.rowHint}>Player state: {playbackStatus}</div>
        {playerError ? <div className={styles.statusError}>Last playback error: {playerError}</div> : null}
        <div className={styles.rowHint} role="status" aria-live="polite">
          {checkedAt ? `Checks completed at ${checkedAt.toLocaleTimeString()}.` : ""}
        </div>
      </section>
    </div>
  );
}
