/**
 * Browser lifecycle (§4.2) and the page probes M0 needs.
 *
 * One persistent context on a DEDICATED FORGE profile (never the user's real
 * Chrome profile — v1.0.5 field failure: the default profile is locked while
 * Chrome runs and Chrome refuses DevTools on it), one page, reused across
 * requests. First run: log into LMArena once inside this window; the login
 * persists in the FORGE profile. Resource-only flags (§8.5) — nothing here
 * touches navigator properties or page fingerprinting; detection is LMArena's
 * business and is disclosed, not engineered around (§0.4).
 */

import { chromium, type BrowserContext, type Page } from 'playwright';
import { existsSync, mkdirSync } from 'node:fs';
import { homedir, platform } from 'node:os';
import { join } from 'node:path';
import { SEL, CANDIDATES, isFilled, type Candidate, type SelectorKey } from './selectors';

// ---------------------------------------------------------------------------
// Constants
// ---------------------------------------------------------------------------

export const ARENA_ORIGIN = 'https://lmarena.ai';

/** §8.5 — resource-only Chrome flags for the automation instance. */
export const RESOURCE_FLAGS = [
  '--disable-background-networking',
  '--disable-component-update',
  '--disable-default-apps',
  '--disable-extensions',
  '--disable-sync',
  '--no-first-run',
  '--no-default-browser-check',
  '--metrics-recording-only',
] as const;

/** Launch failure with an explicit recovery step — never a bare stack trace. */
export class BridgeLaunchError extends Error {
  readonly remediation: string;
  constructor(message: string, remediation: string) {
    super(message);
    this.name = 'BridgeLaunchError';
    this.remediation = remediation;
  }
}

export function defaultChromeProfileDir(): string {
  const home = homedir();
  switch (platform()) {
    case 'win32':
      return join(process.env.LOCALAPPDATA ?? join(home, 'AppData', 'Local'), 'Google', 'Chrome', 'User Data');
    case 'darwin':
      return join(home, 'Library', 'Application Support', 'Google', 'Chrome');
    default:
      return join(home, '.config', 'google-chrome');
  }
}

/**
 * Dedicated FORGE automation profile. NEVER the user's real Chrome profile:
 * that directory is locked while Chrome runs ("profile is in use") and Chrome
 * refuses remote debugging on the default profile ("DevTools remote debugging
 * requires a non-default data directory") — both seen in the v1.0.5 field log.
 */
export function resolveProfileDir(): string {
  const explicit = process.env.FORGE_BRIDGE_PROFILE?.trim();
  if (explicit) return explicit;
  const data = process.env.FORGE_DATA_DIR?.trim();
  const base = data && data.length > 0 ? data : join(homedir(), '.forge');
  return join(base, 'chrome-profile');
}

/** Pure channel choice — unit-tested; never reads env itself. */
export function pickChannel(explicit: string | null, hasChrome: boolean, hasEdge: boolean): string {
  if (explicit && explicit.length > 0) return explicit;
  if (hasChrome) return 'chrome';
  if (hasEdge) return 'msedge';
  return 'chrome'; // launch error carries the remediation
}

function edgePresence(): boolean {
  const plat = platform();
  if (plat === 'win32') {
    const roots = [
      process.env['PROGRAMFILES'] ?? '',
      process.env['PROGRAMFILES(X86)'] ?? '',
      process.env['LOCALAPPDATA'] ?? '',
    ].filter(Boolean);
    for (const r of roots) {
      if (existsSync(join(r, 'Microsoft', 'Edge', 'Application', 'msedge.exe'))) return true;
    }
    return false;
  }
  if (plat === 'darwin') {
    return existsSync('/Applications/Microsoft Edge.app/Contents/Microsoft Edge');
  }
  return existsSync('/usr/bin/microsoft-edge') || existsSync('/usr/bin/microsoft-edge-stable');
}

function channel(): string {
  return pickChannel(
    process.env.FORGE_BRIDGE_CHANNEL?.trim() ?? null,
    probeChromePath() !== null,
    edgePresence(),
  );
}

/**
 * Is a Chrome-family executable present on this machine? Pure filesystem /
 * PATH probe — never launches anything, so diagnostics stay cheap (§9).
 */
function probeChromePath(): string | null {
  const explicit = process.env.FORGE_CHROME_PATH?.trim();
  if (explicit && existsSync(explicit)) {
    return explicit;
  }
  const plat = platform();
  const candidates: string[] = [];
  if (plat === 'win32') {
    const roots = [
      process.env['PROGRAMFILES'] ?? '',
      process.env['PROGRAMFILES(X86)'] ?? '',
      process.env['LOCALAPPDATA'] ?? '',
    ].filter(Boolean);
    for (const r of roots) {
      candidates.push(join(r, 'Google', 'Chrome', 'Application', 'chrome.exe'));
      candidates.push(join(r, 'Google', 'Chrome Beta', 'Application', 'chrome.exe'));
      candidates.push(join(r, 'Chromium', 'Application', 'chrome.exe'));
    }
  } else if (plat === 'darwin') {
    candidates.push('/Applications/Google Chrome.app/Contents/MacOS/Google Chrome');
    candidates.push('/Applications/Chromium.app/Contents/MacOS/Chromium');
  } else {
    candidates.push(
      '/usr/bin/google-chrome',
      '/usr/bin/google-chrome-stable',
      '/usr/bin/chromium',
      '/usr/bin/chromium-browser',
      '/opt/google/chrome/chrome',
    );
  }
  for (const c of candidates) {
    if (existsSync(c)) return c;
  }
  return null;
}

export function probeChromePresence(): { discovered: boolean; path: string | null; channel: string } {
  const path = probeChromePath();
  return { discovered: path !== null, path, channel: channel() };
}

// ---------------------------------------------------------------------------
// Launch
// ---------------------------------------------------------------------------

export type BridgeBrowser = {
  context: BrowserContext;
  page: Page;
  profileDir: string;
  close: () => Promise<void>;
};

export async function launchBridgeBrowser(): Promise<BridgeBrowser> {
  const profileDir = resolveProfileDir();
  mkdirSync(profileDir, { recursive: true });

  // Best-effort stale/active lock notice (Linux/macOS Chrome leaves SingletonLock).
  const lock = join(profileDir, 'SingletonLock');
  if (platform() !== 'win32' && existsSync(lock)) {
    console.warn(
      `browser: a Chrome profile lock exists at ${lock}. If another FORGE ` +
        `automation window is still open, close it — launch would otherwise fail.`,
    );
  }

  let context: BrowserContext;
  try {
    context = await chromium.launchPersistentContext(profileDir, {
      channel: channel(),
      headless: process.env.FORGE_HEADLESS === '1',
      viewport: null,
      args: [...RESOURCE_FLAGS],
    });
  } catch (e) {
    const m = e instanceof Error ? e.message : String(e);
    if (/executable|chrome|chromium/i.test(m) && /not found|doesn't exist|missing/i.test(m)) {
      throw new BridgeLaunchError(
        `Chrome (channel '${channel()}') not found: ${m}`,
        'Install Google Chrome (stable), or set FORGE_BRIDGE_CHANNEL to a channel that exists on this machine.',
      );
    }
    if (/profile|in use|singleton|lock|already running/i.test(m)) {
      throw new BridgeLaunchError(
        `Chrome profile is in use: ${m}`,
        `Close any leftover FORGE automation Chrome window (profile: ${profileDir}) and retry — first run asks you to log into LMArena once in this window.`,
      );
    }
    throw new BridgeLaunchError(
      `Failed to launch Chrome: ${m}`,
      'Confirm Chrome or Edge is installed and the FORGE profile directory is writable, then retry the task.',
    );
  }

  const pages = context.pages();
  const page = pages[0] ?? (await context.newPage());

  return {
    context,
    page,
    profileDir,
    close: async () => {
      await context.close().catch(() => undefined);
    },
  };
}

// ---------------------------------------------------------------------------
// Candidate probing (shared by inspect, verify red-runs, and heuristic fallbacks)
// ---------------------------------------------------------------------------

export type Sample = {
  tag: string;
  id: string | null;
  testId: string | null;
  ariaLabel: string | null;
  text: string;
};

export type CandidateProbe = {
  index: number;
  count: number;
  samples: Sample[];
  /** A stable selector derived from the first match (id/testid/aria), else null. */
  suggestedCss: string | null;
};

export async function probeCandidates(page: Page, key: SelectorKey): Promise<CandidateProbe[]> {
  const cands: Candidate[] = CANDIDATES[key];
  return page.evaluate((items: { css: string; textRe?: string }[]) => {
    const visible = (el: Element): boolean => el.getClientRects().length > 0;
    const suggest = (el: Element): string | null => {
      const id = el.id;
      if (id && /^[A-Za-z][\w-]*$/.test(id)) return `#${id}`;
      const testId = el.getAttribute('data-testid');
      if (testId && /^[A-Za-z][\w:-]*$/.test(testId)) return `[data-testid="${testId}"]`;
      const aria = el.getAttribute('aria-label');
      if (aria && aria.length <= 80 && !aria.includes('"')) return `[aria-label="${aria}"]`;
      return null;
    };
    return items.map((cand, index) => {
      let els: Element[] = [];
      try {
        els = Array.from(document.querySelectorAll(cand.css));
      } catch {
        els = [];
      }
      let re: RegExp | null = null;
      if (cand.textRe) {
        try {
          re = new RegExp(cand.textRe, 'i');
        } catch {
          re = null;
        }
      }
      const matched = els.filter(
        (el) => visible(el) && (!re || re.test((el.textContent ?? '').trim())),
      );
      const samples: Sample[] = matched.slice(0, 3).map((el) => ({
        tag: el.tagName.toLowerCase(),
        id: el.id || null,
        testId: el.getAttribute('data-testid'),
        ariaLabel: el.getAttribute('aria-label'),
        text: (el.textContent ?? '').replace(/\s+/g, ' ').trim().slice(0, 60),
      }));
      return {
        index,
        count: matched.length,
        samples,
        suggestedCss: matched[0] ? suggest(matched[0]) : null,
      };
    });
  }, cands.map((c) => ({ css: c.css, textRe: c.textRe })));
}

export type Resolution =
  | { method: 'sel'; css: string }
  | { method: 'heuristic'; css: string; count: number }
  | { method: 'unresolved'; reason: string };

/**
 * Resolve a field to a working CSS selector: the filled SEL wins; otherwise the
 * candidate table is probed live. `unresolved` is returned, never guessed at.
 */
export async function resolveSelector(page: Page, key: SelectorKey): Promise<Resolution> {
  const sel = SEL[key];
  if (isFilled(sel)) {
    const count = await page.locator(sel).count().catch(() => 0);
    if (count > 0) return { method: 'sel', css: sel };
    return { method: 'unresolved', reason: `SEL.${key} filled but matches 0 elements` };
  }
  const probes = await probeCandidates(page, key);
  const cands = CANDIDATES[key];
  // Prefer high confidence, then any non-zero match.
  for (const want of ['high', 'medium', 'low'] as const) {
    for (let i = 0; i < probes.length; i++) {
      const p = probes[i];
      if (cands[i].match === want && p.count > 0) {
        return { method: 'heuristic', css: p.suggestedCss ?? cands[i].css, count: p.count };
      }
    }
  }
  return { method: 'unresolved', reason: `no candidate matched for ${key}` };
}

// ---------------------------------------------------------------------------
// forceChatMode (§4.2) — run before EVERY request; also the M0 5× gate
// ---------------------------------------------------------------------------

export type ForceChatOutcome = 'ok' | 'recovered' | 'bridge-battle-mode' | 'chat-tab-not-found';

export type ForceChatResult = {
  outcome: ForceChatOutcome;
  details: string;
};

/** Visible controls that look like LMArena's battle vote affordance. */
async function countVoteControls(page: Page): Promise<number> {
  return page.evaluate(() => {
    const visible = (el: Element): boolean => el.getClientRects().length > 0;
    const textRe = /^(vote|both are good|both good)$/i;
    const ariaRe = /^(vote|both are good)\b/i;
    const els = Array.from(
      document.querySelectorAll('button, [role="button"], label, [role="tab"], a'),
    );
    return els.filter((el) => {
      if (!visible(el)) return false;
      const text = (el.textContent ?? '').trim();
      const aria = el.getAttribute('aria-label') ?? '';
      return textRe.test(text) || ariaRe.test(aria);
    }).length;
  });
}

async function clickChatTab(page: Page): Promise<{ clicked: boolean; details: string }> {
  const res = await resolveSelector(page, 'chatTab');
  if (res.method === 'unresolved') return { clicked: false, details: res.reason };
  const loc = page.locator(res.css).first();
  try {
    await loc.waitFor({ state: 'visible', timeout: 5000 });
    await loc.click({ timeout: 5000 });
    return { clicked: true, details: `chatTab via ${res.method}: ${res.css}` };
  } catch (e) {
    const m = e instanceof Error ? e.message : String(e);
    return { clicked: false, details: `chatTab click failed (${res.method}): ${m.split('\n')[0]}` };
  }
}

async function attemptForceChat(page: Page): Promise<{ ok: boolean; battle: boolean; details: string }> {
  const click = await clickChatTab(page);
  if (!click.clicked) return { ok: false, battle: false, details: click.details };
  const votes = await countVoteControls(page);
  if (votes > 0) {
    return { ok: false, battle: true, details: `${click.details}; vote controls visible: ${votes}` };
  }
  return { ok: true, battle: false, details: `${click.details}; vote controls: 0` };
}

/**
 * Click the Chat tab; if a Vote / "Both are good" control is present afterward,
 * treat as battle-mode regression: hard-navigate to a clean conversation, force
 * chat, retry ONCE, else return `bridge-battle-mode` (never parse a two-column
 * battle layout — §4.2).
 */
export async function forceChatMode(page: Page): Promise<ForceChatResult> {
  const first = await attemptForceChat(page);
  if (first.ok) return { outcome: 'ok', details: first.details };
  if (!first.battle) return { outcome: 'chat-tab-not-found', details: first.details };

  // Battle regression: hard-navigate to a clean conversation and retry once.
  await page.goto(`${ARENA_ORIGIN}/`, { waitUntil: 'domcontentloaded', timeout: 30_000 }).catch(() => undefined);
  const second = await attemptForceChat(page);
  if (second.ok) return { outcome: 'recovered', details: `hard-nav recovery; ${second.details}` };
  if (second.battle) {
    return { outcome: 'bridge-battle-mode', details: `battle persists after hard-nav: ${second.details}` };
  }
  return { outcome: 'bridge-battle-mode', details: `recovery lost chatTab: ${second.details}` };
}

// ---------------------------------------------------------------------------
// Login probe
// ---------------------------------------------------------------------------

export type LoginState = { state: boolean; method: 'selector' | 'heuristic'; details: string };

export async function probeLogin(page: Page): Promise<LoginState> {
  const sel = SEL.loggedInMarker;
  if (isFilled(sel)) {
    try {
      const visible = await page.locator(sel).first().isVisible({ timeout: 2000 });
      return { state: visible, method: 'selector', details: `SEL.loggedInMarker ${sel} visible=${visible}` };
    } catch {
      return { state: false, method: 'selector', details: `SEL.loggedInMarker ${sel} not visible` };
    }
  }
  // Heuristic until the selector is filled: signed out shows a password field or
  // a sign-in control. Flagged as heuristic everywhere it is reported.
  const heur = await page.evaluate(() => {
    const visible = (el: Element): boolean => el.getClientRects().length > 0;
    const pwd = Array.from(document.querySelectorAll('input[type="password"]')).some(visible);
    const signIn = Array.from(document.querySelectorAll('button, a, [role="button"]')).some((el) => {
      if (!visible(el)) return false;
      const t = (el.textContent ?? '').trim();
      return t.length <= 40 && /^(log in|login|sign in|signin|sign up|signup|get started)$/i.test(t);
    });
    return { pwd, signIn, path: location.pathname };
  });
  const onAuthPath = /\/(login|signin|sign-?in|auth)\b/i.test(heur.path);
  const state = !heur.pwd && !heur.signIn && !onAuthPath;
  return {
    state,
    method: 'heuristic',
    details: `heuristic(pwd=${heur.pwd}, signIn=${heur.signIn}, path=${heur.path})`,
  };
}

/**
 * M0 step 1: wait for the operator to log in inside the opened Chrome window.
 * Zero Arena requests — this only watches the DOM.
 */
export async function waitForLogin(page: Page, timeoutMs = 180_000): Promise<LoginState> {
  const deadline = Date.now() + timeoutMs;
  let last: LoginState = { state: false, method: 'heuristic', details: 'not probed' };
  while (Date.now() < deadline) {
    last = await probeLogin(page);
    if (last.state) return last;
    await new Promise((r) => setTimeout(r, 2000));
  }
  return last;
}

// ---------------------------------------------------------------------------
// Agent Mode probe (M0 records yes/no — §5)
// ---------------------------------------------------------------------------

export type AgentModeProbe = {
  exists: boolean;
  evidence: string[];
  suggestedCss: string | null;
};

export async function detectAgentMode(page: Page): Promise<AgentModeProbe> {
  const found = await page.evaluate(() => {
    const visible = (el: Element): boolean => el.getClientRects().length > 0;
    const sel =
      'button, [role="tab"], [role="menuitem"], [role="option"], [role="switch"], label, option, summary';
    const els = Array.from(document.querySelectorAll(sel));
    const hits: { tag: string; text: string; id: string | null; aria: string | null; testId: string | null }[] = [];
    const textRe = /^agent(\s+mode)?$/i;
    const ariaRe = /\bagent\b/i;
    for (const el of els) {
      if (!visible(el)) continue;
      const text = (el.textContent ?? '').replace(/\s+/g, ' ').trim();
      const aria = el.getAttribute('aria-label');
      const match = textRe.test(text) || (aria !== null && ariaRe.test(aria) && text.length <= 60);
      if (!match) continue;
      hits.push({
        tag: el.tagName.toLowerCase(),
        text: text.slice(0, 60),
        id: el.id || null,
        aria,
        testId: el.getAttribute('data-testid'),
      });
      if (hits.length >= 5) break;
    }
    return hits;
  });

  const evidence = found.map((h) => {
    const where = h.id ? `#${h.id}` : h.testId ? `[data-testid="${h.testId}"]` : h.aria ? `aria="${h.aria}"` : 'text';
    return `<${h.tag}> ${where} "${h.text}"`;
  });

  let suggestedCss: string | null = null;
  if (found.length === 1) {
    const h = found[0];
    if (h.id && /^[A-Za-z][\w-]*$/.test(h.id)) suggestedCss = `#${h.id}`;
    else if (h.testId && /^[A-Za-z][\w:-]*$/.test(h.testId)) suggestedCss = `[data-testid="${h.testId}"]`;
  }

  return { exists: found.length > 0, evidence, suggestedCss };
}

// ---------------------------------------------------------------------------
// Input limit measurement (M0: client-side only — zero messages sent)
// ---------------------------------------------------------------------------

export type InputLimit = {
  source: 'maxlength' | 'counter' | 'js-truncation' | 'none' | 'skipped';
  limit: number | null;
  observed?: number;
  note: string;
};

/** Pure interpretation of the three client-side signals (unit-tested). */
export function interpretComposerProbe(p: {
  maxlength: number | null;
  counter: number | null;
  probeLength: number;
  accepted: number;
}): InputLimit {
  if (p.maxlength !== null && Number.isFinite(p.maxlength) && p.maxlength > 0) {
    return { source: 'maxlength', limit: p.maxlength, note: 'composer maxlength attribute' };
  }
  if (p.counter !== null && Number.isFinite(p.counter) && p.counter > 0) {
    return { source: 'counter', limit: p.counter, note: 'remaining-chars counter beside composer' };
  }
  if (p.accepted < p.probeLength) {
    return {
      source: 'js-truncation',
      limit: p.accepted,
      observed: p.accepted,
      note: `composer accepted ${p.accepted} of ${p.probeLength} probe characters`,
    };
  }
  return {
    source: 'none',
    limit: null,
    note: 'no client-side cap observed; server-side limit probe deferred to M1 (recorded, not assumed)',
  };
}

function parseCounter(text: string): number | null {
  // "12/500" or "500 remaining" — take the larger number when two appear.
  const nums = (text.match(/\d+/g) ?? []).map(Number).filter((n) => n > 0);
  if (nums.length === 0) return null;
  return Math.max(...nums);
}

export async function measureInputLimit(page: Page): Promise<InputLimit> {
  const res = await resolveSelector(page, 'composer');
  if (res.method === 'unresolved') {
    return { source: 'skipped', limit: null, note: `composer unresolved: ${res.reason}` };
  }
  const css = res.css;
  const loc = page.locator(css).first();

  // 1. maxlength attribute
  const maxlength = await loc
    .getAttribute('maxlength', { timeout: 2000 })
    .then((v) => (v !== null && Number.isFinite(Number(v)) ? Number(v) : null))
    .catch(() => null);

  // 2. counter element (filled SEL only — heuristics here would be guesswork)
  let counter: number | null = null;
  if (isFilled(SEL.inputCounter)) {
    const txt = await page
      .locator(SEL.inputCounter)
      .first()
      .textContent({ timeout: 2000 })
      .catch(() => null);
    counter = txt ? parseCounter(txt) : null;
  }

  // 3. client-side truncation probe — fill a large string, read back what stuck.
  let probeLength = 0;
  let accepted = 0;
  if (maxlength === null && counter === null) {
    probeLength = 100_000;
    const probe = 'abcdefghij'.repeat(probeLength / 10);
    try {
      await loc.fill(probe, { timeout: 10_000 });
      const tag = await loc.evaluate((el) => el.tagName.toLowerCase()).catch(() => '');
      accepted =
        tag === 'textarea'
          ? ((await loc.inputValue().catch(() => '')) ?? '').length
          : ((await loc.textContent().catch(() => '')) ?? '').length;
      await loc.fill('', { timeout: 5000 }).catch(() => undefined);
    } catch (e) {
      const m = e instanceof Error ? e.message.split('\n')[0] : String(e);
      return { source: 'skipped', limit: null, note: `truncation probe failed: ${m}` };
    }
  }

  return interpretComposerProbe({ maxlength, counter, probeLength, accepted });
}
