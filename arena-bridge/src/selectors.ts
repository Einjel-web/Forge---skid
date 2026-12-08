/**
 * SEL.* — the single source of truth for every DOM field FORGE touches.
 *
 * Each value is one of three states:
 *  - `TODO(M0):…`  placeholder — UNVERIFIED. The M0 gate is red while any remains.
 *  - a string      a CSS selector filled from the live DOM and re-checked by
 *                  `npm run verify` on every run (semantic match, not just parse).
 *  - `null`        VERIFIED ABSENT — the M0 inspection proved no such control exists.
 *                  An answer, not an omission.
 *
 * Vote/battle detection is deliberately NOT here: §4.2 defines it as a live text
 * match for a "Vote" / "Both are good" control, so it always runs against the page.
 */

export const SEL = {
  /** The composer input (textarea or contenteditable). */
  composer: 'TODO(M0):composer',
  /** The send button. */
  sendButton: 'TODO(M0):sendButton',
  /** The Chat tab/mode control that forceChatMode clicks before every request. */
  chatTab: 'TODO(M0):chatTab',
  /** Container whose innerText is the authoritative final turn text (§4.2). */
  messageContainer: 'TODO(M0):messageContainer',
  /** Element present iff the user is logged in. */
  loggedInMarker: 'TODO(M0):loggedInMarker',
  /** LMArena's agent-mode affordance, if it exists (M0 records yes/no). null = verified absent. */
  agentModeControl: 'TODO(M0):agentModeControl',
  /** The remaining-chars counter beside the composer, if any. null = verified absent. */
  inputCounter: 'TODO(M0):inputCounter',
} as const;

export type SelectorKey = keyof typeof SEL;
export type SelectorValue = string | null;
export type SelectorMap = Record<SelectorKey, SelectorValue>;

export const SELECTOR_KEYS = Object.keys(SEL) as SelectorKey[];

const PLACEHOLDER_PREFIX = 'TODO(M0):';

export function isPlaceholder(value: SelectorValue): boolean {
  return typeof value === 'string' && value.startsWith(PLACEHOLDER_PREFIX);
}

export function isFilled(value: SelectorValue): value is string {
  return typeof value === 'string' && value.length > 0 && !isPlaceholder(value);
}

/** Pure partition over any selector map (testable without the live page). */
export function partition(values: SelectorMap): {
  filled: SelectorKey[];
  placeholders: SelectorKey[];
  absent: SelectorKey[];
} {
  const filled: SelectorKey[] = [];
  const placeholders: SelectorKey[] = [];
  const absent: SelectorKey[] = [];
  for (const key of SELECTOR_KEYS) {
    const v = values[key];
    if (isPlaceholder(v)) placeholders.push(key);
    else if (v === null) absent.push(key);
    else filled.push(key);
  }
  return { filled, placeholders, absent };
}

/** Live gate status of the checked-in SEL. */
export function gateStatus(): ReturnType<typeof partition> {
  return partition(SEL);
}

// ---------------------------------------------------------------------------
// Candidate table — used by scripts/inspect.ts and by verify's red-run
// suggestions. Confidence governs what `--fill` may write automatically:
// only `high` + exactly-one-match is ever applied without a human looking.
// ---------------------------------------------------------------------------

export type Candidate = {
  /** CSS selector to probe. */
  css: string;
  /**
   * Optional case-insensitive regex source the element's trimmed text must match
   * (applied in-page; stored as a string so this table stays data).
   */
  textRe?: string;
  match: 'high' | 'medium' | 'low';
};

export const CANDIDATES: Record<SelectorKey, Candidate[]> = {
  composer: [
    { css: 'textarea', match: 'high' },
    { css: '[contenteditable="true"]', match: 'medium' },
    { css: 'textarea[placeholder]', match: 'medium' },
  ],
  sendButton: [
    { css: 'button[aria-label*="send" i]', match: 'high' },
    { css: 'button[type="submit"]', match: 'medium' },
    { css: 'form button', match: 'low' },
  ],
  chatTab: [
    { css: '[role="tab"]', textRe: '^chat$', match: 'high' },
    { css: 'button, a', textRe: '^chat$', match: 'high' },
    { css: '[aria-label*="chat" i]', match: 'medium' },
  ],
  messageContainer: [
    { css: '[data-testid*="message" i]', match: 'high' },
    { css: '[class*="message" i]', match: 'medium' },
    { css: 'main', match: 'low' },
  ],
  loggedInMarker: [
    { css: 'button[aria-label*="account" i], button[aria-label*="profile" i], button[aria-label*="user" i]', match: 'medium' },
    { css: '[data-testid*="user" i], [data-testid*="profile" i]', match: 'medium' },
    { css: 'img[alt*="avatar" i]', match: 'low' },
  ],
  agentModeControl: [
    { css: 'button, [role="tab"], [role="menuitem"], label, option', textRe: '^agent\\b', match: 'high' },
    { css: '[aria-label*="agent" i]', match: 'medium' },
  ],
  inputCounter: [
    { css: 'span, div, p', textRe: '^\\d+\\s*/\\s*\\d+$', match: 'high' },
    { css: '[class*="count" i], [class*="counter" i]', match: 'medium' },
  ],
};

/** Fields where "zero matches on the whole page" is a legitimate answer (→ null). */
export const ABSENCE_OK: ReadonlySet<SelectorKey> = new Set<SelectorKey>([
  'agentModeControl',
  'inputCounter',
]);
