/**
 * Rate-limit state for the bridge (§6.6): the browser is single-flight and
 * LMArena may answer 429 with Retry-After. The throttle never sleeps on its
 * own — callers ask `msUntilNext()` and the engine-side retry matrix decides;
 * the bridge answers 429 + retry_after while blocked so nothing is silent.
 */

export class Throttle {
  private blockedUntil = 0;
  private failures = 0;
  private readonly now: () => number;

  constructor(now: () => number = () => Date.now()) {
    this.now = now;
  }

  /** Record a 429 (or equivalent) with its Retry-After hint in seconds. */
  observe429(retryAfterSecs: number): void {
    this.failures += 1;
    const secs = Math.max(1, Math.min(retryAfterSecs, 3600));
    // The newest 429 is authoritative — its Retry-After supersedes an older
    // window (the server is recomputing from live state).
    this.blockedUntil = this.now() + secs * 1000;
  }

  observeSuccess(): void {
    this.failures = 0;
    this.blockedUntil = 0;
  }

  msUntilNext(): number {
    return Math.max(0, this.blockedUntil - this.now());
  }

  isBlocked(): boolean {
    return this.msUntilNext() > 0;
  }

  retryAfterSecs(): number {
    return Math.ceil(this.msUntilNext() / 1000);
  }

  /** Consecutive 429s since the last success — the engine pauses at 5. */
  get consecutiveFailures(): number {
    return this.failures;
  }

  snapshot(): { blocked: boolean; retry_after: number; consecutive_429: number } {
    return {
      blocked: this.isBlocked(),
      retry_after: this.retryAfterSecs(),
      consecutive_429: this.failures,
    };
  }
}
