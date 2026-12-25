import { Disc3, RefreshCw, SlidersVertical } from "lucide-react";
import { useCallback, useEffect, useState } from "react";

import { Slider } from "../../components/ui/Slider";
import { Switch } from "../../components/ui/Switch";
import { resolveActiveEqProfile } from "../../lib/autoeq";
import { api } from "../../lib/ipc";
import {
  type EcoModePreference,
  useEcoMode,
  useEcoModePreference,
} from "../../lib/power";
import { useEqModal } from "../../store/eq";
import type {
  AudioDevice,
  ReplayGainMode,
  Settings,
  TimelineStyle,
  TransitionMode,
  VolumeReadout,
} from "../../lib/types";
import ui from "../../styles/ui.module.css";
import styles from "../../styles/settings.module.css";

const REPLAYGAIN_LABELS: Record<ReplayGainMode, string> = {
  off: "Off",
  auto: "Auto",
  track: "Track",
  album: "Album",
};

const ECO_MODE_LABELS: Record<EcoModePreference, string> = {
  auto: "Auto",
  on: "On",
  off: "Off",
};

interface PlaybackSectionProps {
  form: Settings;
  update: (patch: Partial<Settings>) => void;
}

export function PlaybackSection({ form, update }: PlaybackSectionProps) {
  const [devices, setDevices] = useState<AudioDevice[]>([]);
  const [loadingDevices, setLoadingDevices] = useState(false);
  const [ecoPref, setEcoPref] = useEcoModePreference();
  const ecoActive = useEcoMode();

  const loadDevices = useCallback(async () => {
    setLoadingDevices(true);
    try {
      const list = await api.listAudioDevices();
      setDevices(list);
    } catch {
      /* ignore device enumeration failures */
    } finally {
      setLoadingDevices(false);
    }
  }, []);

  useEffect(() => {
    void loadDevices();
  }, [loadDevices]);

  const currentDevice = form.audioDevice ?? "";
  const missingSavedDevice =
    currentDevice !== "" && !devices.some((d) => d.id === currentDevice);

  return (
    <div className={styles.stack}>
      <section className={styles.betaGroup}>
        <div className={styles.betaGroupTitle}>Audio &amp; EQ</div>

        <div className={styles.field}>
          <div className={styles.rowBetween}>
            <div className={styles.rowText}>
              <div className={styles.rowLabel}>Audio output device</div>
              <div className={styles.rowHint}>
                Choose a specific output sink, or follow the OS default.
              </div>
            </div>
            <button
              type="button"
              className={`${ui.button} ${ui.ghost}`}
              onClick={() => void loadDevices()}
              disabled={loadingDevices}
              title="Refresh audio devices"
            >
              <RefreshCw size={14} />
              Refresh
            </button>
          </div>
          <select
            className={ui.input}
            aria-label="Audio output device"
            value={currentDevice}
            onChange={(event) =>
              update({ audioDevice: event.target.value || null })
            }
          >
            <option value="">System default</option>
            {missingSavedDevice ? (
              <option value={currentDevice}>
                {currentDevice} (disconnected)
              </option>
            ) : null}
            {devices.map((device) => (
              <option key={device.id} value={device.id}>
                {device.name}
                {device.isDefault ? " (Default)" : ""}
              </option>
            ))}
          </select>
        </div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Parametric EQ</div>
            <div className={styles.rowHint}>
              {form.eq?.enabled
                ? `Active profile: ${resolveActiveEqProfile(form.eq, form.audioDevice).name}. Import AutoEQ .txt profiles and link curves per device.`
                : "Multi-band parametric equalizer with AutoEQ / EqualizerAPO .txt import and per-device switching."}
            </div>
          </div>
          <button
            type="button"
            className={`${ui.button} ${ui.ghost} ${styles.rowActions}`}
            onClick={() => useEqModal.getState().openModal()}
          >
            <SlidersVertical size={14} />
            Open EQ
          </button>
        </div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Volume readout</div>
            <div className={styles.rowHint}>
              Display volume as a percentage or decibel attenuation (-60 to 0
              dB). Hold Shift while scrolling for 0.5 dB fine steps.
            </div>
          </div>
          <div className={ui.segmented}>
            {(["percent", "db"] as VolumeReadout[]).map((mode) => (
              <button
                key={mode}
                type="button"
                className={`${ui.segment} ${(form.volumeReadout ?? "percent") === mode ? ui.segmentActive : ""}`}
                onClick={() => update({ volumeReadout: mode })}
              >
                {mode === "percent" ? "%" : "dB"}
              </button>
            ))}
          </div>
        </div>
      </section>

      <section className={styles.betaGroup}>
        <div className={styles.betaGroupTitle}>ReplayGain</div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Mode</div>
            <div className={styles.rowHint}>
              Off, smart auto (album for sequential albums, track for shuffle or
              playlists), track, or album.
            </div>
          </div>
          <div className={`${ui.segmented} ${styles.compactSegmented}`}>
            {(["off", "auto", "track", "album"] as ReplayGainMode[]).map(
              (mode) => (
                <button
                  key={mode}
                  type="button"
                  className={`${ui.segment} ${form.replaygain === mode ? ui.segmentActive : ""}`}
                  onClick={() => update({ replaygain: mode })}
                >
                  {REPLAYGAIN_LABELS[mode]}
                </button>
              ),
            )}
          </div>
        </div>

        <div>
          <div className={styles.rowBetween}>
            <div className={styles.rowText}>
              <div className={styles.rowLabel}>Pre-amp</div>
              <div className={styles.rowHint}>
                Extra headroom or gain applied on top of ReplayGain.
              </div>
            </div>
            <span className={styles.preampValue}>
              {form.replaygainPreamp > 0 ? "+" : ""}
              {form.replaygainPreamp.toFixed(0)} dB
            </span>
          </div>
          <Slider
            value={form.replaygainPreamp + 12}
            max={24}
            step={1}
            ariaLabel="ReplayGain pre-amp"
            onChange={(value) =>
              update({ replaygainPreamp: Math.round(value - 12) })
            }
          />
        </div>
      </section>

      <section className={styles.betaGroup}>
        <div className={styles.betaGroupTitle}>Playback &amp; transitions</div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Resume on launch</div>
            <div className={styles.rowHint}>
              Restore the last queue, track and position, and start playing
              automatically.
            </div>
          </div>
          <Switch
            checked={form.resumePlayback}
            onChange={(value) => update({ resumePlayback: value })}
            label="Resume playback on launch"
          />
        </div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Track transitions</div>
            <div className={styles.rowHint}>
              Gapless for album listening, or a short fade at each boundary.
            </div>
          </div>
          <div className={ui.segmented}>
            {(["gapless", "fade"] as TransitionMode[]).map((mode) => (
              <button
                key={mode}
                type="button"
                className={`${ui.segment} ${form.transitionMode === mode ? ui.segmentActive : ""}`}
                onClick={() => update({ transitionMode: mode })}
              >
                {mode === "gapless" ? "Gapless" : "Fade"}
              </button>
            ))}
          </div>
        </div>

        {form.transitionMode === "fade" ? (
          <div>
            <div className={styles.rowBetween}>
              <div className={styles.rowText}>
                <div className={styles.rowLabel}>Fade length</div>
                <div className={styles.rowHint}>
                  How long the volume ramp lasts at each track boundary.
                </div>
              </div>
              <span className={styles.preampValue}>{form.fadeSeconds}s</span>
            </div>
            <Slider
              value={Math.max(0, form.fadeSeconds - 1)}
              max={7}
              step={1}
              ariaLabel="Fade length"
              onChange={(value) =>
                update({ fadeSeconds: Math.round(value) + 1 })
              }
            />
          </div>
        ) : null}

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Timeline</div>
            <div className={styles.rowHint}>
              A plain progress bar, or a waveform drawn from the track's peaks.
            </div>
          </div>
          <div className={ui.segmented}>
            {(["normal", "waveform"] as TimelineStyle[]).map((style) => (
              <button
                key={style}
                type="button"
                className={`${ui.segment} ${form.timelineStyle === style ? ui.segmentActive : ""}`}
                onClick={() => update({ timelineStyle: style })}
              >
                {style === "normal" ? "Normal" : "Waveform"}
              </button>
            ))}
          </div>
        </div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Battery Eco Mode</div>
            <div className={styles.rowHint}>
              Caps visualizer/lyrics frame rate and disables heavy blur effects
              to save power. Auto activates only while running on battery
              {ecoPref === "auto"
                ? ` (currently ${ecoActive ? "active" : "inactive"})`
                : ""}
              .
            </div>
          </div>
          <div className={ui.segmented}>
            {(["auto", "on", "off"] as EcoModePreference[]).map((mode) => (
              <button
                key={mode}
                type="button"
                className={`${ui.segment} ${ecoPref === mode ? ui.segmentActive : ""}`}
                onClick={() => setEcoPref(mode)}
              >
                {ECO_MODE_LABELS[mode]}
              </button>
            ))}
          </div>
        </div>
      </section>

      <section className={styles.betaGroup}>
        <div className={styles.betaGroupTitle}>Fullscreen &amp; backdrop</div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Mid-song lyric waiting dots</div>
            <div className={styles.rowHint}>
              Show animated dots during instrumental breaks between lines (intro
              dots always show).
            </div>
          </div>
          <Switch
            checked={form.lyricsInterludeDots}
            onChange={(value) => update({ lyricsInterludeDots: value })}
            label="Mid-song lyric waiting dots"
          />
        </div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>Fullscreen player glass panel</div>
            <div className={styles.rowHint}>
              Frame the artwork and playback controls in a dark translucent card
              in fullscreen mode.
            </div>
          </div>
          <Switch
            checked={form.fullscreenGlassPanel ?? true}
            onChange={(value) => update({ fullscreenGlassPanel: value })}
            label="Fullscreen player glass panel"
          />
        </div>

        <div className={styles.rowBetween}>
          <div className={styles.rowText}>
            <div className={styles.rowLabel}>
              Auto-hide fullscreen bar &amp; cursor
            </div>
            <div className={styles.rowHint}>
              Hide the top controls and mouse pointer after a period of
              inactivity in fullscreen mode.
            </div>
          </div>
          <Switch
            checked={form.fullscreenAutoHideChrome ?? true}
            onChange={(value) => update({ fullscreenAutoHideChrome: value })}
            label="Auto-hide fullscreen bar and cursor"
          />
        </div>

        {(form.fullscreenAutoHideChrome ?? true) ? (
          <div>
            <div className={styles.rowBetween}>
              <div className={styles.rowText}>
                <div className={styles.rowLabel}>Auto-hide delay</div>
                <div className={styles.rowHint}>
                  Seconds of inactivity before hiding the top bar and cursor.
                </div>
              </div>
              <span className={styles.preampValue}>
                {form.fullscreenAutoHideSeconds ?? 4}s
              </span>
            </div>
            <Slider
              value={Math.max(0, (form.fullscreenAutoHideSeconds ?? 4) - 2)}
              max={13}
              step={1}
              ariaLabel="Fullscreen auto-hide delay"
              onChange={(value) =>
                update({ fullscreenAutoHideSeconds: Math.round(value) + 2 })
              }
            />
          </div>
        ) : null}

        <div>
          <div className={styles.rowBetween}>
            <div className={styles.rowText}>
              <div className={styles.rowLabel}>Ambient backdrop vividness</div>
              <div className={styles.rowHint}>
                Color richness and glow intensity behind the fullscreen player.
              </div>
            </div>
            <span className={styles.preampValue}>
              {Math.round((form.ambientVividness ?? 1.25) * 100)}%
            </span>
          </div>
          <Slider
            value={Math.round(((form.ambientVividness ?? 1.25) - 0.5) * 20)}
            max={30}
            step={1}
            ariaLabel="Ambient backdrop vividness"
            onChange={(value) =>
              update({
                ambientVividness: Math.round((0.5 + value / 20) * 100) / 100,
              })
            }
          />
        </div>

        <div>
          <div className={styles.rowBetween}>
            <div className={styles.rowText}>
              <div className={styles.rowLabel}>Ambient backdrop speed</div>
              <div className={styles.rowHint}>
                How quickly the fullscreen color field drifts and transitions.
              </div>
            </div>
            <span className={styles.preampValue}>
              {(form.ambientSpeed ?? 1.5).toFixed(2).replace(/\.00$/, "")}x
            </span>
          </div>
          <Slider
            value={Math.round(((form.ambientSpeed ?? 1.5) - 0.25) * 4)}
            max={11}
            step={1}
            ariaLabel="Ambient backdrop speed"
            onChange={(value) =>
              update({
                ambientSpeed: Math.round((0.25 + value / 4) * 100) / 100,
              })
            }
          />
        </div>

        <div>
          <div className={styles.rowBetween}>
            <div className={styles.rowText}>
              <div className={styles.rowLabel}>Backdrop dithering</div>
              <div className={styles.rowHint}>
                Fine monochrome noise over ambient gradients to break up 8-bit
                color banding.
              </div>
            </div>
            <span className={styles.preampValue}>
              {(form.ambientDither ?? true) &&
              (form.ambientDitherStrength ?? 0.35) > 0
                ? `${Math.round((form.ambientDitherStrength ?? 0.35) * 100)}%`
                : "Off"}
            </span>
          </div>
          <Slider
            value={
              (form.ambientDither ?? true)
                ? Math.round((form.ambientDitherStrength ?? 0.35) * 20)
                : 0
            }
            max={20}
            step={1}
            ariaLabel="Backdrop dithering strength"
            onChange={(value) => {
              const strength = Math.round((value / 20) * 100) / 100;
              update({
                ambientDither: strength > 0,
                ambientDitherStrength: strength,
              });
            }}
          />
        </div>

        <div>
          <div className={styles.rowBetween}>
            <div className={styles.rowText}>
              <div className={styles.rowLabel}>Backdrop film grain</div>
              <div className={styles.rowHint}>
                Organic monochrome film grain that is stronger in darker shadows
                and fades in bright highlights.
              </div>
            </div>
            <span className={styles.preampValue}>
              {(form.ambientGrain ?? 0.15) > 0
                ? `${Math.round((form.ambientGrain ?? 0.15) * 100)}%`
                : "Off"}
            </span>
          </div>
          <Slider
            value={Math.round((form.ambientGrain ?? 0.15) * 20)}
            max={20}
            step={1}
            ariaLabel="Backdrop film grain"
            onChange={(value) =>
              update({
                ambientGrain: Math.round((value / 20) * 100) / 100,
              })
            }
          />
        </div>
      </section>
    </div>
  );
}

export function PlaybackIcon() {
  return <Disc3 size={18} />;
}
