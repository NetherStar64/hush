/**
 * Latest live spectrum frame from the Rust audio pipeline.
 *
 * This is intentionally kept outside React state: the engine emits frames at
 * ~25 Hz while playing, and updating a Zustand store that often would churn
 * the active row component unnecessarily. Visualizers read this value in a
 * requestAnimationFrame loop and draw directly to the DOM/canvas.
 */

export const SPECTRUM_BANDS = 5;
export const SPECTRUM_DETAILED_BANDS = 32;

interface SpectrumFrame {
  bands: number[];
  detailed: number[];
  receivedAt: number;
}

let frame: SpectrumFrame = {
  bands: new Array(SPECTRUM_BANDS).fill(0),
  detailed: new Array(SPECTRUM_DETAILED_BANDS).fill(0),
  receivedAt: 0,
};

export function setSpectrumBands(bands: number[], detailed?: number[]) {
  frame = {
    bands: bands.slice(0, SPECTRUM_BANDS),
    detailed:
      detailed && detailed.length >= SPECTRUM_DETAILED_BANDS
        ? detailed.slice(0, SPECTRUM_DETAILED_BANDS)
        : frame.detailed,
    receivedAt: performance.now(),
  };
}

export function getSpectrumBands(): SpectrumFrame {
  return frame;
}
