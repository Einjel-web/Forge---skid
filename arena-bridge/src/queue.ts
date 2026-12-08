/**
 * Single-flight queue (§4.3): Playwright drives one page — two concurrent
 * turns would interleave keystrokes. One browser operation at a time, FIFO.
 * Failures release the lane; they never wedge the queue.
 */

export class SerialQueue {
  private tail: Promise<void> = Promise.resolve();
  private depth = 0;

  /** Enqueue `fn`; resolves/rejects with fn's own result. */
  run<T>(fn: () => Promise<T>): Promise<T> {
    this.depth += 1;
    const result = this.tail.then(() => fn());
    this.tail = result.then(
      () => {
        this.depth -= 1;
      },
      () => {
        this.depth -= 1;
      },
    );
    return result;
  }

  /** Number of queued + running operations (for /diagnostics). */
  get pending(): number {
    return this.depth;
  }
}
