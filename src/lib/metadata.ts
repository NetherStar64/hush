import type { Contributor, ItemDate, Song } from "./types";

export interface CreditGroup {
  roleLabel: string;
  priority: number;
  entries: { name: string; artistId?: string }[];
}

const ROLE_ORDER: Record<string, { label: string; priority: number }> = {
  mastering: { label: "Mastering Engineer", priority: 1 },
  "mastering engineer": { label: "Mastering Engineer", priority: 1 },
  mixer: { label: "Mixing Engineer", priority: 2 },
  mix: { label: "Mixing Engineer", priority: 2 },
  "mixing engineer": { label: "Mixing Engineer", priority: 2 },
  producer: { label: "Producer", priority: 3 },
  engineer: { label: "Engineer", priority: 4 },
  recording: { label: "Recording Engineer", priority: 5 },
  composer: { label: "Composer", priority: 6 },
  lyricist: { label: "Lyricist", priority: 7 },
  arranger: { label: "Arranger", priority: 8 },
  conductor: { label: "Conductor", priority: 9 },
  performer: { label: "Performer", priority: 10 },
  remixer: { label: "Remixer", priority: 11 },
  djmixer: { label: "DJ Mixer", priority: 12 },
};

function titleCase(text: string): string {
  return text
    .replace(/[_-]+/g, " ")
    .trim()
    .replace(/\b\w/g, (ch) => ch.toUpperCase());
}

export function formatRoleLabel(role: string, subRole?: string): {
  label: string;
  priority: number;
} {
  const normRole = role.trim().toLowerCase();
  const normSub = subRole?.trim().toLowerCase();

  if (normSub && ROLE_ORDER[normSub]) {
    return ROLE_ORDER[normSub];
  }
  const base = ROLE_ORDER[normRole];
  if (base) {
    if (normSub) {
      return {
        label: `${base.label} (${titleCase(subRole!.trim())})`,
        priority: base.priority + 0.1,
      };
    }
    return base;
  }
  const label = normSub
    ? `${titleCase(role)} (${titleCase(subRole!)})`
    : titleCase(role || "Contributor");
  return { label, priority: 50 };
}

/**
 * Group OpenSubsonic contributors by normalized role, prioritizing mastering,
 * mixing, production, and engineering credits for audiophile inspection.
 */
export function groupCredits(
  contributors: Contributor[] | undefined,
  displayComposer?: string,
): CreditGroup[] {
  const map = new Map<
    string,
    { priority: number; entries: Map<string, { name: string; artistId?: string }> }
  >();

  const add = (
    roleLabel: string,
    priority: number,
    name: string,
    artistId?: string,
  ) => {
    const cleanName = name.trim();
    if (!cleanName) return;
    let group = map.get(roleLabel);
    if (!group) {
      group = { priority, entries: new Map() };
      map.set(roleLabel, group);
    }
    const key = cleanName.toLowerCase();
    const existing = group.entries.get(key);
    if (!existing || (!existing.artistId && artistId)) {
      group.entries.set(key, { name: cleanName, artistId });
    }
  };

  for (const c of contributors ?? []) {
    const rawName = c.artist?.name?.trim();
    if (!rawName) continue;
    const { label, priority } = formatRoleLabel(c.role, c.subRole);
    // Navidrome often stores combined multi-person credits (e.g. "A, B & C")
    // as a single contributor string. Split those into clean deduplicated names.
    const parts = rawName
      .split(/\s*(?:,|;|\s+&\s+)\s*/)
      .map((p) => p.trim())
      .filter(Boolean);
    if (parts.length > 1) {
      for (const part of parts) {
        add(label, priority, part);
      }
    } else {
      add(label, priority, rawName, c.artist.id);
    }
  }

  if (displayComposer?.trim() && !map.has("Composer")) {
    for (const part of displayComposer.split(/[;,]/)) {
      add("Composer", 6, part);
    }
  }

  return [...map.entries()]
    .map(([roleLabel, data]) => ({
      roleLabel,
      priority: data.priority,
      entries: [...data.entries.values()],
    }))
    .sort(
      (a, b) =>
        a.priority - b.priority || a.roleLabel.localeCompare(b.roleLabel),
    );
}

/** Format channel count into a human-friendly label (e.g., "2 ch (Stereo)"). */
export function formatChannels(count?: number): string | null {
  if (!count || count <= 0) return null;
  if (count === 1) return "1 ch (Mono)";
  if (count === 2) return "2 ch (Stereo)";
  if (count === 6) return "6 ch (5.1)";
  if (count === 8) return "8 ch (7.1)";
  return `${count} ch`;
}

/** Format a ReplayGain dB value (e.g., "-7.42 dB", "+1.20 dB"). */
export function formatGainDb(gain?: number): string | null {
  if (gain == null || !Number.isFinite(gain)) return null;
  const sign = gain > 0 ? "+" : "";
  return `${sign}${gain.toFixed(2)} dB`;
}

/** Format a linear ReplayGain peak alongside its dBFS equivalent. */
export function formatPeak(peak?: number): string | null {
  if (peak == null || !Number.isFinite(peak) || peak <= 0) return null;
  const dbfs = 20 * Math.log10(peak);
  const dbfsText = Math.abs(dbfs) < 0.005 ? "0.00" : dbfs.toFixed(2);
  return `${peak.toFixed(4)} (${dbfsText} dBFS)`;
}

/** Format an OpenSubsonic `ItemDate` as ISO-like `YYYY`, `YYYY-MM`, or `YYYY-MM-DD`. */
export function formatItemDate(date?: ItemDate): string | null {
  if (!date?.year) return null;
  const parts = [String(date.year)];
  if (date.month) {
    parts.push(String(date.month).padStart(2, "0"));
    if (date.day) {
      parts.push(String(date.day).padStart(2, "0"));
    }
  }
  return parts.join("-");
}

/** Format byte size into human-readable units (MB / GB / KB). */
export function formatBytes(bytes?: number): string | null {
  if (bytes == null || !Number.isFinite(bytes) || bytes <= 0) return null;
  if (bytes >= 1024 * 1024 * 1024) {
    return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }
  if (bytes >= 1024 * 1024) {
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }
  if (bytes >= 1024) {
    return `${(bytes / 1024).toFixed(0)} KB`;
  }
  return `${bytes} B`;
}

/** Aggregate album-wide credits across all tracks. */
export function aggregateAlbumCredits(songs: Song[]): CreditGroup[] {
  const allContributors: Contributor[] = [];
  const composers: string[] = [];
  for (const song of songs) {
    if (song.contributors?.length) {
      allContributors.push(...song.contributors);
    }
    if (song.displayComposer?.trim()) {
      composers.push(song.displayComposer.trim());
    }
  }
  return groupCredits(
    allContributors,
    composers.length ? composers.join("; ") : undefined,
  );
}
