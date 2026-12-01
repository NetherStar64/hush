export interface FinishedScrobble {
  id: string;
  elapsedMs: number;
}

/**
 * Tracks how long the current track has actually been playing. Paused time is
 * excluded so a long pause cannot turn a short listen into a submission.
 */
export class ScrobbleClock {
  private id: string | null = null;
  private accumulatedMs = 0;
  private resumedAt: number | null = null;

  begin(id: string | null, now: number): void {
    this.stop(now);
    if (!id) return;
    this.id = id;
    this.accumulatedMs = 0;
    this.resumedAt = now;
  }

  pause(now: number): void {
    if (this.resumedAt == null) return;
    this.accumulatedMs += now - this.resumedAt;
    this.resumedAt = null;
  }

  resume(now: number): void {
    if (!this.id || this.resumedAt != null) return;
    this.resumedAt = now;
  }

  stop(now: number): FinishedScrobble | null {
    if (!this.id) return null;
    this.pause(now);
    const finished = { id: this.id, elapsedMs: this.accumulatedMs };
    this.id = null;
    this.accumulatedMs = 0;
    this.resumedAt = null;
    return finished;
  }
}
