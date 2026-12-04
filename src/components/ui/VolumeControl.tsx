import { Volume1, Volume2, VolumeX } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { usePresence } from "../../lib/usePresence";
import {
  VOLUME_FINE_STEP_DB,
  VOLUME_WHEEL_STEP_DB,
  formatVolume,
  stepVolumeByDb,
} from "../../lib/volume";
import { usePlayer } from "../../store/player";
import { useSettings } from "../../store/settings";
import ui from "../../styles/ui.module.css";
import { Slider } from "./Slider";

interface VolumeControlProps {
  className?: string;
  sliderClassName?: string;
  buttonClassName?: string;
  sliderWrapClassName?: string;
}

const HIDE_DELAY_MS = 900;

/**
 * Volume slider used by the player bar and the fullscreen view: scrolling over
 * the slider steps the perceptual dB volume (hold Shift for 0.5 dB fine steps)
 * and a transient readout chip appears whenever the volume changes.
 */
export function VolumeControl({
  className = "",
  sliderClassName = "",
  buttonClassName = "",
  sliderWrapClassName = "",
}: VolumeControlProps) {
  const volume = usePlayer((state) => state.volume);
  const muted = usePlayer((state) => state.muted);
  const setVolume = usePlayer((state) => state.setVolume);
  const toggleMute = usePlayer((state) => state.toggleMute);
  const readout = useSettings(
    (state) => state.settings?.volumeReadout ?? "percent",
  );

  const wrapRef = useRef<HTMLDivElement>(null);
  const hideTimer = useRef<number | null>(null);
  const firstRender = useRef(true);
  const [showReadout, setShowReadout] = useState(false);
  const { mounted: readoutMounted, closing: readoutClosing } = usePresence(
    showReadout,
    100,
  );

  const flash = () => {
    setShowReadout(true);
    if (hideTimer.current != null) window.clearTimeout(hideTimer.current);
    hideTimer.current = window.setTimeout(() => {
      hideTimer.current = null;
      setShowReadout(false);
    }, HIDE_DELAY_MS);
  };

  useEffect(() => {
    if (firstRender.current) {
      firstRender.current = false;
      return;
    }
    flash();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [volume]);

  useEffect(() => {
    return () => {
      if (hideTimer.current != null) window.clearTimeout(hideTimer.current);
    };
  }, []);

  useEffect(() => {
    const element = wrapRef.current;
    if (!element) return;

    // React's onWheel is passive; a native listener is needed to stop the
    // surrounding page from scrolling while the volume changes.
    const onWheel = (event: WheelEvent) => {
      if (event.deltaY === 0) return;
      event.preventDefault();
      const direction = event.deltaY < 0 ? 1 : -1;
      const stepDb = event.shiftKey ? VOLUME_FINE_STEP_DB : VOLUME_WHEEL_STEP_DB;
      const state = usePlayer.getState();
      const next = stepVolumeByDb(state.volume, direction * stepDb);
      state.setVolume(next);
    };

    element.addEventListener("wheel", onWheel, { passive: false });
    return () => element.removeEventListener("wheel", onWheel);
  }, []);

  const label = formatVolume(volume, readout);
  const icon =
    muted || volume === 0 ? (
      <VolumeX size={17} />
    ) : volume < 0.5 ? (
      <Volume1 size={17} />
    ) : (
      <Volume2 size={17} />
    );

  const rootClasses = [ui.volumeControl, className].filter(Boolean).join(" ");
  const wrapClasses = [ui.volumeSliderWrap, sliderWrapClassName]
    .filter(Boolean)
    .join(" ");

  return (
    <div className={rootClasses}>
      <button
        type="button"
        className={buttonClassName}
        onClick={() => toggleMute()}
        aria-label={muted ? "Unmute" : "Mute"}
        title={`${label} — ${muted ? "unmute" : "mute"} (Shift + scroll for 0.5 dB steps)`}
      >
        {icon}
      </button>
      <div className={wrapClasses} ref={wrapRef}>
        <Slider
          className={sliderClassName}
          value={volume}
          max={1}
          step={0.001}
          ariaLabel={`Volume ${label}`}
          onChange={(value) => setVolume(value)}
        />
        {readoutMounted ? (
          <span
            className={`${ui.volumePercent} ${
              readoutClosing ? ui.volumePercentClosing : ""
            }`}
          >
            {label}
          </span>
        ) : null}
      </div>
    </div>
  );
}
