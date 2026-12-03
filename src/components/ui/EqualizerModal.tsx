import {
  Check,
  Copy,
  Headphones,
  Link2,
  Plus,
  RotateCcw,
  Sparkles,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type PointerEvent as ReactPointerEvent,
  type WheelEvent as ReactWheelEvent,
} from "react";

import {
  STARTER_PRESETS,
  defaultEqConfig,
  exportEqualizerApo,
  makeFlatProfile,
  parseEqualizerApo,
  resolveActiveEqProfile,
} from "../../lib/autoeq";
import {
  bandResponseDb,
  compositeResponseDb,
  computeAutoHeadroom,
  formatFreqLabel,
  freqToNormX,
  normXToFreq,
} from "../../lib/eqMath";
import { api } from "../../lib/ipc";
import type {
  AudioDevice,
  EqBand,
  EqConfig,
  EqFilterType,
  EqProfile,
} from "../../lib/types";
import { useEqModal } from "../../store/eq";
import { useSettings } from "../../store/settings";
import { useToast } from "../../store/toast";
import styles from "../../styles/equalizer.module.css";
import ui from "../../styles/ui.module.css";
import { Modal } from "./Modal";
import { Slider } from "./Slider";

const SVG_W = 860;
const SVG_H = 284;
const PAD_L = 42;
const PAD_R = 18;
const PAD_T = 20;
const PAD_B = 28;
const PLOT_W = SVG_W - PAD_L - PAD_R;
const PLOT_H = SVG_H - PAD_T - PAD_B;
const FREQ_TICKS = [20, 50, 100, 200, 500, 1000, 2000, 5000, 10000, 20000];
const DB_RANGE = 15; // +/- 15 dB visible range (auto-expands if needed)

const FILTER_LABELS: Record<EqFilterType, string> = {
  peak: "Peak",
  "low-shelf": "Low Shelf",
  "high-shelf": "High Shelf",
};

function dbToY(db: number, range: number): number {
  const clamped = Math.max(-range, Math.min(range, db));
  return PAD_T + ((range - clamped) / (2 * range)) * PLOT_H;
}

function yToDb(y: number, range: number): number {
  const norm = (y - PAD_T) / PLOT_H;
  const db = range - norm * 2 * range;
  return Math.max(-24, Math.min(12, Math.round(db * 10) / 10));
}

function freqToX(freq: number): number {
  return PAD_L + freqToNormX(freq) * PLOT_W;
}

function xToFreq(x: number): number {
  const norm = (x - PAD_L) / PLOT_W;
  const raw = normXToFreq(norm);
  if (raw < 100) return Math.round(raw);
  if (raw < 1000) return Math.round(raw / 5) * 5;
  return Math.round(raw / 10) * 10;
}

function buildCurvePath(
  evalFn: (freq: number) => number,
  range: number,
  samples = 180,
): { line: string; area: string } {
  const pts: [number, number][] = [];
  for (let i = 0; i <= samples; i += 1) {
    const t = i / samples;
    const freq = normXToFreq(t);
    const x = PAD_L + t * PLOT_W;
    const y = dbToY(evalFn(freq), range);
    pts.push([x, y]);
  }
  const zeroY = dbToY(0, range);
  const line = pts
    .map(([x, y], i) => `${i === 0 ? "M" : "L"}${x.toFixed(1)},${y.toFixed(1)}`)
    .join(" ");
  const area = `${line} L${(PAD_L + PLOT_W).toFixed(1)},${zeroY.toFixed(1)} L${PAD_L.toFixed(1)},${zeroY.toFixed(1)} Z`;
  return { line, area };
}

export function EqualizerModal() {
  const open = useEqModal((state) => state.open);
  const closeModal = useEqModal((state) => state.closeModal);
  const settings = useSettings((state) => state.settings);
  const patchSettings = useSettings((state) => state.patch);

  const [draft, setDraft] = useState<EqConfig>(() =>
    settings?.eq ? structuredClone(settings.eq) : defaultEqConfig(),
  );
  const [devices, setDevices] = useState<AudioDevice[]>([]);
  const [selectedBand, setSelectedBand] = useState(0);
  const [draggingBand, setDraggingBand] = useState<number | null>(null);
  const [importOpen, setImportOpen] = useState(false);
  const [importName, setImportName] = useState("");
  const [importText, setImportText] = useState("");
  const [copiedExport, setCopiedExport] = useState(false);

  const svgRef = useRef<SVGSVGElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const draftRef = useRef(draft);
  draftRef.current = draft;

  const currentDeviceId = settings?.audioDevice ?? "";

  useEffect(() => {
    if (!open) return;
    setDraft(settings?.eq ? structuredClone(settings.eq) : defaultEqConfig());
    setImportOpen(false);
    void api
      .listAudioDevices()
      .then(setDevices)
      .catch(() => {});
  }, [open, settings?.eq]);

  const currentDeviceName = useMemo(() => {
    if (!currentDeviceId) return "System default";
    return (
      devices.find((d) => d.id === currentDeviceId)?.name ?? currentDeviceId
    );
  }, [devices, currentDeviceId]);

  const activeProfile = useMemo(
    () => resolveActiveEqProfile(draft, currentDeviceId || null),
    [draft, currentDeviceId],
  );

  const isLinkedToDevice =
    draft.deviceProfiles[currentDeviceId] === activeProfile.id;

  useEffect(() => {
    if (selectedBand >= activeProfile.bands.length) {
      setSelectedBand(Math.max(0, activeProfile.bands.length - 1));
    }
  }, [activeProfile.bands.length, selectedBand]);

  const commit = useCallback(
    (next: EqConfig, persist: boolean) => {
      setDraft(next);
      draftRef.current = next;
      void api.playerSetEq(next).catch(() => {});
      if (persist) {
        void patchSettings({ eq: next }).catch(() => {});
      }
    },
    [patchSettings],
  );

  const updateActiveProfile = useCallback(
    (updater: (profile: EqProfile) => EqProfile, persist: boolean) => {
      const prev = draftRef.current;
      const target = resolveActiveEqProfile(prev, currentDeviceId || null);
      const profiles = prev.profiles.map((p) =>
        p.id === target.id ? updater(p) : p,
      );
      commit({ ...prev, profiles }, persist);
    },
    [commit, currentDeviceId],
  );

  const updateBand = useCallback(
    (index: number, patch: Partial<EqBand>, persist: boolean) => {
      updateActiveProfile(
        (profile) => ({
          ...profile,
          bands: profile.bands.map((b, i) =>
            i === index ? { ...b, ...patch } : b,
          ),
        }),
        persist,
      );
    },
    [updateActiveProfile],
  );

  const dbRange = useMemo(() => {
    const maxAbs = activeProfile.bands.reduce(
      (acc, b) => Math.max(acc, Math.abs(b.gain)),
      0,
    );
    return maxAbs > 12 ? 24 : DB_RANGE;
  }, [activeProfile.bands]);

  const dbTicks = useMemo(
    () => (dbRange > 15 ? [18, 12, 6, 0, -6, -12, -18] : [12, 6, 0, -6, -12]),
    [dbRange],
  );

  const composite = useMemo(
    () =>
      buildCurvePath(
        (f) => compositeResponseDb(activeProfile.bands, f),
        dbRange,
      ),
    [activeProfile.bands, dbRange],
  );

  const selectedBandObj = activeProfile.bands[selectedBand] ?? null;

  const selectedBandCurve = useMemo(() => {
    if (!selectedBandObj || !selectedBandObj.enabled) return "";
    return buildCurvePath(
      (f) => bandResponseDb(selectedBandObj, f),
      dbRange,
      140,
    ).line;
  }, [selectedBandObj, dbRange]);

  const svgPoint = (clientX: number, clientY: number) => {
    const svg = svgRef.current;
    if (!svg) return null;
    const rect = svg.getBoundingClientRect();
    if (!rect.width || !rect.height) return null;
    return {
      x: ((clientX - rect.left) / rect.width) * SVG_W,
      y: ((clientY - rect.top) / rect.height) * SVG_H,
    };
  };

  const onNodePointerDown = (
    index: number,
    event: ReactPointerEvent<SVGGElement>,
  ) => {
    event.stopPropagation();
    setSelectedBand(index);
    setDraggingBand(index);
    (event.currentTarget as Element).setPointerCapture(event.pointerId);
  };

  const onSvgPointerMove = (event: ReactPointerEvent<SVGSVGElement>) => {
    if (draggingBand == null) return;
    const pt = svgPoint(event.clientX, event.clientY);
    if (!pt) return;
    const freq = xToFreq(pt.x);
    const gain = yToDb(pt.y, dbRange);
    updateBand(draggingBand, { freq, gain, enabled: true }, false);
  };

  const onSvgPointerUp = () => {
    if (draggingBand == null) return;
    setDraggingBand(null);
    void patchSettings({ eq: draftRef.current }).catch(() => {});
  };

  const onNodeWheel = (
    index: number,
    event: ReactWheelEvent<SVGGElement>,
  ) => {
    event.preventDefault();
    event.stopPropagation();
    const band = activeProfile.bands[index];
    if (!band) return;
    const factor = event.deltaY < 0 ? 1.12 : 1 / 1.12;
    const nextQ = Math.max(
      0.1,
      Math.min(18, Math.round(band.q * factor * 100) / 100),
    );
    setSelectedBand(index);
    updateBand(index, { q: nextQ }, true);
  };

  const selectProfile = (profileId: string) => {
    const next: EqConfig = {
      ...draft,
      activeProfileId: profileId,
      deviceProfiles: { ...draft.deviceProfiles },
    };
    if (next.deviceProfiles[currentDeviceId]) {
      next.deviceProfiles[currentDeviceId] = profileId;
    }
    commit(next, true);
  };

  const toggleLinkToDevice = () => {
    const deviceProfiles = { ...draft.deviceProfiles };
    if (isLinkedToDevice) {
      delete deviceProfiles[currentDeviceId];
      useToast.getState().show(`Unlinked EQ profile from ${currentDeviceName}`);
    } else {
      deviceProfiles[currentDeviceId] = activeProfile.id;
      useToast
        .getState()
        .show(`Linked “${activeProfile.name}” to ${currentDeviceName}`);
    }
    commit({ ...draft, deviceProfiles }, true);
  };

  const addBand = () => {
    if (activeProfile.bands.length >= 24) return;
    const nextBand: EqBand = {
      freq: 1000,
      gain: 0,
      q: 1.41,
      filterType: "peak",
      enabled: true,
    };
    updateActiveProfile(
      (profile) => ({ ...profile, bands: [...profile.bands, nextBand] }),
      true,
    );
    setSelectedBand(activeProfile.bands.length);
  };

  const removeBand = (index: number) => {
    if (activeProfile.bands.length <= 1) return;
    updateActiveProfile(
      (profile) => ({
        ...profile,
        bands: profile.bands.filter((_, i) => i !== index),
      }),
      true,
    );
    setSelectedBand((prev) => Math.max(0, Math.min(prev, activeProfile.bands.length - 2)));
  };

  const resetActiveProfile = () => {
    updateActiveProfile(
      (profile) => ({
        ...profile,
        preamp: 0,
        bands: profile.bands.map((b) => ({ ...b, gain: 0, enabled: true })),
      }),
      true,
    );
  };

  const applyAutoHeadroom = () => {
    const preamp = computeAutoHeadroom(activeProfile.bands);
    updateActiveProfile((profile) => ({ ...profile, preamp }), true);
  };

  const loadStarterPreset = (preset: EqProfile) => {
    const existing = draft.profiles.find((p) => p.id === preset.id);
    const profiles = existing
      ? draft.profiles
      : [...draft.profiles, structuredClone(preset)];
    const deviceProfiles = { ...draft.deviceProfiles };
    if (deviceProfiles[currentDeviceId]) {
      deviceProfiles[currentDeviceId] = preset.id;
    }
    commit(
      {
        ...draft,
        enabled: true,
        activeProfileId: preset.id,
        profiles,
        deviceProfiles,
      },
      true,
    );
    setSelectedBand(0);
  };

  const deleteActiveProfile = () => {
    if (draft.profiles.length <= 1 || activeProfile.id === "flat") return;
    const profiles = draft.profiles.filter((p) => p.id !== activeProfile.id);
    const fallbackId = profiles[0]?.id ?? "flat";
    const deviceProfiles = { ...draft.deviceProfiles };
    for (const [dev, profId] of Object.entries(deviceProfiles)) {
      if (profId === activeProfile.id) delete deviceProfiles[dev];
    }
    commit(
      {
        ...draft,
        activeProfileId: fallbackId,
        profiles,
        deviceProfiles,
      },
      true,
    );
  };

  const parsedImport = useMemo(
    () => (importText.trim() ? parseEqualizerApo(importText) : null),
    [importText],
  );

  const onFilePicked = (file: File | undefined) => {
    if (!file) return;
    const baseName = file.name
      .replace(/\.txt$/i, "")
      .replace(/\s*ParametricEQ$/i, "")
      .trim();
    if (!importName.trim()) setImportName(baseName || "Imported AutoEQ");
    void file.text().then((content) => setImportText(content));
  };

  const confirmImport = () => {
    if (!parsedImport || !parsedImport.bands.length) return;
    const id = `autoeq-${Date.now()}`;
    const name = importName.trim() || "AutoEQ Profile";
    const profile: EqProfile = {
      id,
      name,
      preamp: parsedImport.preamp,
      bands: parsedImport.bands,
    };
    const deviceProfiles = { ...draft.deviceProfiles };
    if (deviceProfiles[currentDeviceId]) {
      deviceProfiles[currentDeviceId] = id;
    }
    commit(
      {
        ...draft,
        enabled: true,
        activeProfileId: id,
        profiles: [...draft.profiles, profile],
        deviceProfiles,
      },
      true,
    );
    setImportOpen(false);
    setImportName("");
    setImportText("");
    setSelectedBand(0);
    useToast
      .getState()
      .show(`Imported “${name}” (${profile.bands.length} bands)`);
  };

  const onCopyExport = () => {
    const text = exportEqualizerApo(activeProfile);
    void navigator.clipboard?.writeText(text).then(() => {
      setCopiedExport(true);
      window.setTimeout(() => setCopiedExport(false), 1400);
      useToast.getState().show("Copied EqualizerAPO profile to clipboard");
    });
  };

  const onCreateBlankProfile = () => {
    const id = `custom-${Date.now()}`;
    const name = `Custom ${draft.profiles.length}`;
    const profile = makeFlatProfile(id, name);
    commit(
      {
        ...draft,
        activeProfileId: id,
        profiles: [...draft.profiles, profile],
      },
      true,
    );
  };

  return (
    <Modal
      open={open}
      title="Parametric EQ"
      onClose={closeModal}
      className={styles.modal}
    >
      <div className={styles.modalHeader}>
        <div className={styles.modalTitleGroup}>
          <span className={styles.modalTitle}>Parametric EQ</span>
          <button
            type="button"
            className={`${styles.powerBtn} ${draft.enabled ? styles.powerBtnOn : ""}`}
            onClick={() => commit({ ...draft, enabled: !draft.enabled }, true)}
            aria-pressed={draft.enabled}
          >
            <span className={styles.powerDot} />
            {draft.enabled ? "Active" : "Bypassed"}
          </button>
        </div>
        <button
          type="button"
          className={styles.closeBtn}
          onClick={closeModal}
          aria-label="Close Parametric EQ"
        >
          <X size={16} />
        </button>
      </div>

      <div className={styles.shell}>
        {/* Top controls */}
        <div className={styles.toolbar}>
          <div className={styles.toolbarLeft}>
            <select
              className={styles.profileSelect}
              aria-label="EQ Profile"
              value={activeProfile.id}
              onChange={(e) => selectProfile(e.target.value)}
            >
              {draft.profiles.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.name}
                </option>
              ))}
            </select>

            <button
              type="button"
              className={styles.iconBtn}
              onClick={onCreateBlankProfile}
              title="New custom profile"
            >
              <Plus size={14} />
              New
            </button>
          </div>

          <div className={styles.toolbarRight}>
            <button
              type="button"
              className={`${styles.iconBtn} ${importOpen ? styles.iconBtnActive : ""}`}
              onClick={() => setImportOpen((v) => !v)}
            >
              <Upload size={14} />
              Import AutoEQ
            </button>
            <button
              type="button"
              className={styles.iconBtn}
              onClick={onCopyExport}
              title="Copy as EqualizerAPO .txt"
            >
              {copiedExport ? <Check size={14} /> : <Copy size={14} />}
              Export
            </button>
            <button
              type="button"
              className={styles.iconBtn}
              onClick={resetActiveProfile}
              title="Flatten all bands"
            >
              <RotateCcw size={14} />
            </button>
            {activeProfile.id !== "flat" && draft.profiles.length > 1 ? (
              <button
                type="button"
                className={styles.iconBtn}
                onClick={deleteActiveProfile}
                title="Delete profile"
              >
                <Trash2 size={14} />
              </button>
            ) : null}
          </div>
        </div>

        {/* AutoEQ / EqualizerAPO Import drawer */}
        {importOpen ? (
          <div className={styles.importPanel}>
            <div className={styles.importHeader}>
              <span className={styles.importTitle}>
                Import AutoEQ / EqualizerAPO (.txt)
              </span>
              <input
                ref={fileInputRef}
                type="file"
                accept=".txt,text/plain"
                style={{ display: "none" }}
                onChange={(e) => onFilePicked(e.target.files?.[0])}
              />
              <button
                type="button"
                className={styles.iconBtn}
                onClick={() => fileInputRef.current?.click()}
              >
                <Upload size={13} />
                Choose .txt file
              </button>
            </div>
            <div className={styles.importRow}>
              <input
                type="text"
                className={styles.importName}
                placeholder="Profile name (e.g. Sennheiser HD 600 — Oratory1990)"
                value={importName}
                onChange={(e) => setImportName(e.target.value)}
              />
            </div>
            <textarea
              className={styles.importTextarea}
              placeholder={
                "Preamp: -6.2 dB\nFilter 1: ON LSC Fc 105 Hz Gain 5.5 dB Q 0.70\nFilter 2: ON PK Fc 215 Hz Gain -2.4 dB Q 1.15"
              }
              value={importText}
              onChange={(e) => setImportText(e.target.value)}
            />
            <div className={styles.importFooter}>
              <span>
                {parsedImport
                  ? parsedImport.bands.length > 0
                    ? `Detected ${parsedImport.bands.length} bands · Preamp ${parsedImport.preamp.toFixed(1)} dB`
                    : "No valid EqualizerAPO Filter lines found."
                  : "Paste Oratory1990 / AutoEQ ParametricEQ text or choose a .txt file."}
              </span>
              <button
                type="button"
                className={`${ui.button} ${ui.primary}`}
                disabled={!parsedImport || parsedImport.bands.length === 0}
                onClick={confirmImport}
              >
                Import Profile
              </button>
            </div>
          </div>
        ) : null}

        {/* Interactive Frequency Response Graph */}
        <div
          className={`${styles.graphCard} ${!draft.enabled ? styles.graphCardDisabled : ""}`}
        >
          <svg
            ref={svgRef}
            className={styles.graphSvg}
            viewBox={`0 0 ${SVG_W} ${SVG_H}`}
            preserveAspectRatio="none"
            onPointerMove={onSvgPointerMove}
            onPointerUp={onSvgPointerUp}
            onPointerCancel={onSvgPointerUp}
          >
            <defs>
              <linearGradient id="hushEqFill" x1="0" y1="0" x2="0" y2="1">
                <stop offset="0%" stopColor="rgba(244,244,247,0.16)" />
                <stop offset="50%" stopColor="rgba(244,244,247,0.03)" />
                <stop offset="100%" stopColor="rgba(244,244,247,0.12)" />
              </linearGradient>
            </defs>
            {/* Vertical log-frequency grid */}
            {FREQ_TICKS.map((freq) => {
              const x = freqToX(freq);
              return (
                <g key={freq}>
                  <line
                    x1={x}
                    y1={PAD_T}
                    x2={x}
                    y2={PAD_T + PLOT_H}
                    className={styles.gridLine}
                  />
                  <text
                    x={x}
                    y={SVG_H - 8}
                    textAnchor="middle"
                    className={styles.axisLabel}
                  >
                    {formatFreqLabel(freq)}
                  </text>
                </g>
              );
            })}

            {/* Horizontal dB grid */}
            {dbTicks.map((db) => {
              const y = dbToY(db, dbRange);
              return (
                <g key={db}>
                  <line
                    x1={PAD_L}
                    y1={y}
                    x2={PAD_L + PLOT_W}
                    y2={y}
                    className={db === 0 ? styles.gridZero : styles.gridLine}
                  />
                  <text
                    x={PAD_L - 8}
                    y={y + 3}
                    textAnchor="end"
                    className={styles.axisLabel}
                  >
                    {db > 0 ? `+${db}` : db}
                  </text>
                </g>
              );
            })}

            {/* Shaded response area & selected band hairline */}
            <path
              d={composite.area}
              className={styles.compositeArea}
              fill="url(#hushEqFill)"
            />
            {selectedBandCurve ? (
              <path d={selectedBandCurve} className={styles.bandCurve} />
            ) : null}
            <path d={composite.line} className={styles.compositeStroke} />

            {/* Interactive draggable band nodes */}
            {activeProfile.bands.map((band, index) => {
              const x = freqToX(band.freq);
              const y = dbToY(band.gain, dbRange);
              const isSelected = index === selectedBand;
              const isMuted = !band.enabled;
              return (
                <g
                  key={index}
                  className={styles.nodeGroup}
                  onPointerDown={(e) => onNodePointerDown(index, e)}
                  onDoubleClick={() => updateBand(index, { gain: 0 }, true)}
                  onWheel={(e) => onNodeWheel(index, e)}
                >
                  {isSelected ? (
                    <circle cx={x} cy={y} r={16} className={styles.nodeHalo} />
                  ) : null}
                  <circle
                    cx={x}
                    cy={y}
                    r={isSelected ? 10 : 8.5}
                    className={`${styles.nodeCircle} ${
                      isSelected ? styles.nodeCircleSelected : ""
                    } ${isMuted ? styles.nodeCircleMuted : ""}`}
                  />
                  <text
                    x={x}
                    y={y}
                    className={`${styles.nodeIndex} ${
                      isSelected ? styles.nodeIndexSelected : ""
                    } ${isMuted ? styles.nodeIndexMuted : ""}`}
                  >
                    {index + 1}
                  </text>
                </g>
              );
            })}
          </svg>

          {selectedBandObj ? (
            <div className={styles.graphHud}>
              <span>Band {selectedBand + 1}</span>
              <span className={styles.hudSep}>·</span>
              <span>{Math.round(selectedBandObj.freq)} Hz</span>
              <span className={styles.hudSep}>·</span>
              <span>
                {selectedBandObj.gain > 0 ? "+" : ""}
                {selectedBandObj.gain.toFixed(1)} dB
              </span>
              <span className={styles.hudSep}>·</span>
              <span>Q {selectedBandObj.q.toFixed(2)}</span>
            </div>
          ) : null}

          <div className={styles.graphHint}>
            Drag nodes · Scroll on node for Q · Double-click to zero
          </div>
        </div>

        {/* Preamp & Per-Device Link */}
        <div className={styles.bottomControls}>
          <div className={styles.preampBar}>
            <span className={styles.preampLabel}>Preamp</span>
            <Slider
              value={activeProfile.preamp + 18}
              max={24}
              step={0.1}
              ariaLabel="EQ Preamp"
              onChange={(v) =>
                updateActiveProfile(
                  (p) => ({ ...p, preamp: Math.round((v - 18) * 10) / 10 }),
                  true,
                )
              }
            />
            <span className={styles.preampValue}>
              {activeProfile.preamp > 0 ? "+" : ""}
              {activeProfile.preamp.toFixed(1)} dB
            </span>
            <button
              type="button"
              className={styles.iconBtn}
              onClick={applyAutoHeadroom}
              title="Automatically set preamp so peak boost never clips 0 dBFS"
            >
              <Sparkles size={13} />
              Auto headroom
            </button>
          </div>

          <div className={styles.deviceBar}>
            <div className={styles.deviceInfo} title={currentDeviceName}>
              <Headphones size={14} />
              <span className={styles.deviceName}>{currentDeviceName}</span>
            </div>
            <button
              type="button"
              className={`${styles.iconBtn} ${isLinkedToDevice ? styles.iconBtnActive : ""}`}
              onClick={toggleLinkToDevice}
              title="Automatically switch to this EQ profile whenever this output device is active"
            >
              <Link2 size={13} />
              {isLinkedToDevice ? "Linked" : "Link"}
            </button>
          </div>
        </div>

        {/* Selected Band Precision Controls */}
        {selectedBandObj ? (
          <div className={styles.inspector}>
            <div className={styles.inspectorGroup}>
              <span className={styles.bandTag}>Band {selectedBand + 1}</span>
              <div className={ui.segmented}>
                {(["low-shelf", "peak", "high-shelf"] as EqFilterType[]).map(
                  (ft) => (
                    <button
                      key={ft}
                      type="button"
                      className={`${ui.segment} ${
                        selectedBandObj.filterType === ft ? ui.segmentActive : ""
                      }`}
                      onClick={() =>
                        updateBand(selectedBand, { filterType: ft }, true)
                      }
                    >
                      {FILTER_LABELS[ft]}
                    </button>
                  ),
                )}
              </div>
            </div>

            <div className={styles.inspectorGroup}>
              <label className={styles.numField}>
                Hz
                <input
                  type="number"
                  className={styles.numInput}
                  min={20}
                  max={20000}
                  step={1}
                  value={Math.round(selectedBandObj.freq)}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v)) {
                      updateBand(
                        selectedBand,
                        { freq: Math.max(20, Math.min(20000, v)) },
                        true,
                      );
                    }
                  }}
                />
              </label>
              <label className={styles.numField}>
                dB
                <input
                  type="number"
                  className={styles.numInput}
                  min={-24}
                  max={12}
                  step={0.1}
                  value={Number(selectedBandObj.gain.toFixed(1))}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v)) {
                      updateBand(
                        selectedBand,
                        { gain: Math.max(-24, Math.min(12, v)) },
                        true,
                      );
                    }
                  }}
                />
              </label>
              <label className={styles.numField}>
                Q
                <input
                  type="number"
                  className={styles.numInput}
                  min={0.1}
                  max={18}
                  step={0.05}
                  value={Number(selectedBandObj.q.toFixed(2))}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    if (Number.isFinite(v)) {
                      updateBand(
                        selectedBand,
                        { q: Math.max(0.1, Math.min(18, v)) },
                        true,
                      );
                    }
                  }}
                />
              </label>
              <button
                type="button"
                className={`${styles.iconBtn} ${selectedBandObj.enabled ? styles.iconBtnActive : ""}`}
                onClick={() =>
                  updateBand(
                    selectedBand,
                    { enabled: !selectedBandObj.enabled },
                    true,
                  )
                }
              >
                {selectedBandObj.enabled ? "On" : "Muted"}
              </button>
              <button
                type="button"
                className={styles.iconBtn}
                onClick={() => removeBand(selectedBand)}
                disabled={activeProfile.bands.length <= 1}
                title="Remove band"
              >
                <Trash2 size={13} />
              </button>
            </div>
          </div>
        ) : null}

        {/* Band chips + Starter curves */}
        <div className={styles.footerMeta}>
          <div className={styles.bandChips}>
            {activeProfile.bands.map((band, i) => (
              <button
                key={i}
                type="button"
                className={`${styles.bandChip} ${
                  i === selectedBand ? styles.bandChipSelected : ""
                } ${!band.enabled ? styles.bandChipMuted : ""}`}
                onClick={() => setSelectedBand(i)}
              >
                <span>{i + 1}</span>
                <span>{formatFreqLabel(band.freq)}</span>
                <span>
                  {band.gain > 0 ? "+" : ""}
                  {band.gain.toFixed(1)}
                </span>
              </button>
            ))}
            {activeProfile.bands.length < 24 ? (
              <button
                type="button"
                className={styles.bandChip}
                onClick={addBand}
                title="Add parametric band"
              >
                <Plus size={12} />
                Add
              </button>
            ) : null}
          </div>

          <div className={styles.presetRow}>
            <span className={styles.presetLabel}>Presets:</span>
            {STARTER_PRESETS.map((preset) => (
              <button
                key={preset.id}
                type="button"
                className={styles.iconBtn}
                onClick={() => loadStarterPreset(preset)}
              >
                {preset.name}
              </button>
            ))}
          </div>
        </div>
      </div>
    </Modal>
  );
}
