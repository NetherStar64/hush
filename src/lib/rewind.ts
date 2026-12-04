import type { RewindStats } from "./types";

const MONTH_LABELS = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
];

export const WEEKDAY_LABELS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];

export function monthLabels(): string[] {
  return MONTH_LABELS;
}

const numberFormatter = new Intl.NumberFormat();

function formatNumber(value: number): string {
  return numberFormatter.format(Math.max(0, Math.round(value)));
}

/** Compact duration for stat rows: "42 min", "3 hr 12 min", "1,204 hr". */
export function formatListenTime(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0 min";
  const totalMinutes = Math.round(ms / 60_000);
  if (totalMinutes < 1) return "<1 min";
  if (totalMinutes < 60) return `${totalMinutes} min`;
  const hours = Math.floor(totalMinutes / 60);
  const minutes = totalMinutes % 60;
  if (hours >= 1000) return `${formatNumber(hours)} hr`;
  return minutes ? `${hours} hr ${minutes} min` : `${hours} hr`;
}

/** Friendly headline duration: "42 minutes", "1,204 hours". */
export function formatListenTimeLong(ms: number): string {
  if (!Number.isFinite(ms) || ms <= 0) return "0 minutes";
  const totalMinutes = Math.round(ms / 60_000);
  if (totalMinutes < 1) return "<1 minute";
  if (totalMinutes < 60) {
    return `${formatNumber(totalMinutes)} ${
      totalMinutes === 1 ? "minute" : "minutes"
    }`;
  }
  const hours = Math.round(totalMinutes / 60);
  return `${formatNumber(hours)} ${hours === 1 ? "hour" : "hours"}`;
}

/** Whole days represented by a listening duration. */
export function listeningDays(ms: number): number {
  if (!Number.isFinite(ms) || ms <= 0) return 0;
  return Math.round(ms / 86_400_000);
}

/** Rounded percentage, clamped to 0–100. */
export function percentOf(value: number, total: number): number {
  if (!Number.isFinite(value) || !Number.isFinite(total) || total <= 0) {
    return 0;
  }
  return Math.max(0, Math.min(100, Math.round((value / total) * 100)));
}

export interface RewindArchetype {
  title: string;
  text: string;
}

/**
 * A lightweight, deterministic "listening personality" for the recap's final
 * slide. Derived from the local hour histogram, genre concentration, and how
 * many artists were new this year.
 */
export function rewindArchetype(stats: RewindStats): RewindArchetype {
  if (!stats.totalMs) {
    return {
      title: "A quiet year",
      text: "Your Rewind fills up as you listen. Put something on and come back.",
    };
  }

  // Prefer the later hour on ties, so equal evening/night listening still
  // reads as a night-owl year.
  const topHour = stats.hours.lastIndexOf(Math.max(...stats.hours));
  const topGenre = stats.topGenres[0];
  const genreTotal =
    stats.genreTotalMs > 0
      ? stats.genreTotalMs
      : stats.topGenres.reduce((sum, genre) => sum + genre.ms, 0);
  const genreShare =
    topGenre && genreTotal > 0 ? topGenre.ms / genreTotal : 0;
  const newShare =
    stats.uniqueArtists > 0 ? stats.newArtists / stats.uniqueArtists : 0;
  const topArtist = stats.topArtists[0]?.name;
  const topTrack = stats.topTracks[0];

  if (topHour >= 22 || topHour < 5) {
    return {
      title: "Night owl",
      text: topArtist
        ? `Most of your listening happened after dark, with ${topArtist} close by.`
        : "Most of your listening happened after dark.",
    };
  }

  if (topHour >= 5 && topHour < 9) {
    return {
      title: "Early bird",
      text: topTrack
        ? `You eased into the day with ${topTrack.title} on repeat.`
        : "You eased into the day with music.",
    };
  }

  if (stats.hasPriorHistory && newShare >= 0.5 && stats.newArtists > 0) {
    return {
      title: "Explorer",
      text: `${stats.newArtists} of the ${stats.uniqueArtists} artists you played were new to you this year.`,
    };
  }

  if (topGenre && genreShare >= 0.5) {
    return {
      title: `${topGenre.name} devotee`,
      text: `More than half of your listening lived in ${topGenre.name}.`,
    };
  }

  return {
    title: "Steady listener",
    text: topArtist
      ? `${topArtist} led a year of comfortable, consistent listening.`
      : "A year of comfortable, consistent listening.",
  };
}
