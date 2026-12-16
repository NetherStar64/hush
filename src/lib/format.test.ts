import { describe, expect, it } from "vitest";

import {
  formatBitrate,
  formatDuration,
  formatFormat,
  formatSampleRate,
  formatTime,
  isExplicit,
} from "./format";

describe("formatTime", () => {
  it("formats minutes and seconds", () => {
    expect(formatTime(0)).toBe("0:00");
    expect(formatTime(9)).toBe("0:09");
    expect(formatTime(65.9)).toBe("1:05");
    expect(formatTime(3600)).toBe("1:00:00");
    expect(formatTime(3725)).toBe("1:02:05");
  });

  it("falls back to 0:00 for invalid input", () => {
    expect(formatTime(undefined)).toBe("0:00");
    expect(formatTime(null)).toBe("0:00");
    expect(formatTime(Number.NaN)).toBe("0:00");
    expect(formatTime(-5)).toBe("0:00");
  });
});

describe("formatSampleRate", () => {
  it("drops the decimal for whole-kilohertz rates", () => {
    expect(formatSampleRate(96000)).toBe("96 kHz");
    expect(formatSampleRate(48000)).toBe("48 kHz");
  });

  it("keeps one decimal for fractional rates", () => {
    expect(formatSampleRate(44100)).toBe("44.1 kHz");
    expect(formatSampleRate(88200)).toBe("88.2 kHz");
  });

  it("returns null when unknown", () => {
    expect(formatSampleRate(undefined)).toBeNull();
    expect(formatSampleRate(0)).toBeNull();
  });
});

describe("formatBitrate", () => {
  it("uses kbps below 1000 and Mbps above", () => {
    expect(formatBitrate(320)).toBe("320 kbps");
    expect(formatBitrate(1411.2)).toBe("1.4 Mbps");
    expect(formatBitrate(undefined)).toBeNull();
  });
});

describe("formatDuration", () => {
  it("formats short durations in minutes", () => {
    expect(formatDuration(0)).toBe("0 min");
    expect(formatDuration(59)).toBe("1 min");
    expect(formatDuration(2520)).toBe("42 min");
  });

  it("formats hours without a zero minute part", () => {
    expect(formatDuration(3600)).toBe("1 hr");
    expect(formatDuration(3720)).toBe("1 hr 2 min");
    expect(formatDuration(3 * 3600)).toBe("3 hr");
    expect(formatDuration(3600 + 8 * 60)).toBe("1 hr 8 min");
  });

  it("spells out units with long=true", () => {
    expect(formatDuration(60, true)).toBe("1 minute");
    expect(formatDuration(2520, true)).toBe("42 minutes");
    expect(formatDuration(3600, true)).toBe("1 hour");
    expect(formatDuration(3600 + 8 * 60, true)).toBe("1 hour 8 minutes");
    expect(formatDuration(undefined, true)).toBe("0 minutes");
  });
});

describe("formatFormat", () => {
  it("maps container suffixes to display names", () => {
    expect(formatFormat("mpeg")).toBe("MP3");
    expect(formatFormat("mp4")).toBe("M4A");
    expect(formatFormat("wv")).toBe("WAVPACK");
    expect(formatFormat("flac")).toBe("FLAC");
    expect(formatFormat("xyz")).toBe("XYZ");
  });

  it("returns null without a suffix", () => {
    expect(formatFormat(null)).toBeNull();
    expect(formatFormat(undefined)).toBeNull();
  });
});

describe("isExplicit", () => {
  it("detects the explicit flag and the 🅴 title suffix", () => {
    expect(isExplicit({ explicitStatus: "explicit" })).toBe(true);
    expect(isExplicit({ explicitStatus: "clean" })).toBe(false);
    expect(isExplicit({ title: "Song \u{1F174}" })).toBe(true);
    expect(isExplicit({ title: "Song" })).toBe(false);
    expect(isExplicit(null)).toBe(false);
  });
});
