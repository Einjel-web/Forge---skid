/**
 * Structural DOM fingerprint (§9): a hash of *shape*, not content —
 * tag, role, id, class set, aria/name/type attributes, child count, text sample —
 * for the four elements FORGE depends on. A LMArena UI change that alters any of
 * them changes the hash, which flips `verified:false` before requests go out.
 *
 * The hash functions are pure so the self-test can prove determinism and drift
 * detection without a browser; `captureFingerprint` is the page glue.
 */

import { createHash } from 'node:crypto';
import type { Page } from 'playwright';
import { SEL, type SelectorKey } from './selectors';

/** The four fields §9 watches. */
export const WATCHED: readonly SelectorKey[] = [
  'composer',
  'sendButton',
  'chatTab',
  'messageContainer',
] as const;

export type ElementSnapshot = {
  key: string;
  /** 'MISSING' when the selector resolved to nothing — itself a drift signal. */
  tag: string;
  role: string | null;
  id: string | null;
  classes: string[];
  ariaLabel: string | null;
  name: string | null;
  type: string | null;
  childCount: number;
  textSample: string;
};

export type Fingerprint = {
  /** Page URL at capture time (informational; not hashed into comparison key set). */
  url: string;
  elements: ElementSnapshot[];
};

function canonicalElement(el: ElementSnapshot): string {
  // Stable ordering: sorted classes, fixed field order, no whitespace variance.
  return JSON.stringify([
    el.key,
    el.tag,
    el.role,
    el.id,
    [...el.classes].sort(),
    el.ariaLabel,
    el.name,
    el.type,
    el.childCount,
    el.textSample,
  ]);
}

/** Canonical serialization — equal fingerprints ⇒ byte-identical strings. */
export function snapshotToCanonical(fp: Fingerprint): string {
  const els = [...fp.elements]
    .sort((a, b) => a.key.localeCompare(b.key))
    .map(canonicalElement);
  return JSON.stringify(els);
}

/** Full sha256 hex of the canonical form. */
export function hashFingerprint(fp: Fingerprint): string {
  return createHash('sha256').update(snapshotToCanonical(fp), 'utf8').digest('hex');
}

/** Short form for display (first 12 hex chars). */
export function shortHash(hash: string): string {
  return hash.slice(0, 12);
}

export type FingerprintDiff = {
  /** True when baseline and current are structurally identical. */
  same: boolean;
  /** Human-readable drift lines; empty when same. */
  lines: string[];
};

/** Compare two fingerprints field-by-field (§9 drift report). */
export function diffFingerprints(baseline: Fingerprint, current: Fingerprint): FingerprintDiff {
  const lines: string[] = [];
  const byKey = (fp: Fingerprint) => new Map(fp.elements.map((e) => [e.key, e]));
  const b = byKey(baseline);
  const c = byKey(current);

  for (const key of new Set([...b.keys(), ...c.keys()])) {
    const be = b.get(key);
    const ce = c.get(key);
    if (!be && ce) {
      lines.push(`${key}: new element (${ce.tag}) not in baseline`);
      continue;
    }
    if (be && !ce) {
      lines.push(`${key}: element missing (was ${be.tag})`);
      continue;
    }
    if (!be || !ce) continue;
    if (be.tag !== ce.tag) lines.push(`${key}: tag ${be.tag} → ${ce.tag}`);
    if (be.role !== ce.role) lines.push(`${key}: role ${be.role} → ${ce.role}`);
    if (be.id !== ce.id) lines.push(`${key}: id ${be.id} → ${ce.id}`);
    const bc = [...be.classes].sort().join(' ');
    const cc = [...ce.classes].sort().join(' ');
    if (bc !== cc) lines.push(`${key}: classes [${bc}] → [${cc}]`);
    if (be.ariaLabel !== ce.ariaLabel) lines.push(`${key}: aria-label ${be.ariaLabel} → ${ce.ariaLabel}`);
    if (be.name !== ce.name) lines.push(`${key}: name ${be.name} → ${ce.name}`);
    if (be.type !== ce.type) lines.push(`${key}: type ${be.type} → ${ce.type}`);
    if (be.childCount !== ce.childCount) lines.push(`${key}: childCount ${be.childCount} → ${ce.childCount}`);
    if (be.textSample !== ce.textSample) {
      lines.push(`${key}: text sample "${be.textSample}" → "${ce.textSample}"`);
    }
    if (be.tag === 'MISSING') lines.push(`${key}: baseline element itself was MISSING`);
  }

  return { same: lines.length === 0, lines };
}

// ---------------------------------------------------------------------------
// Page glue
// ---------------------------------------------------------------------------

/**
 * Capture the structural fingerprint of WATCHED elements on the live page.
 * Runs entirely in-page; only plain data crosses the boundary.
 */
export async function captureFingerprint(page: Page): Promise<Fingerprint> {
  const keys = WATCHED.map((k) => ({ key: k, css: SEL[k] }));
  const raw = await page.evaluate((items: { key: string; css: string | null }[]) => {
    const sample = (t: string | null, max: number): string =>
      (t ?? '').replace(/\s+/g, ' ').trim().slice(0, max);
    return items.map(({ key, css }) => {
      if (typeof css !== 'string' || css.length === 0) {
        return {
          key,
          tag: 'MISSING',
          role: null,
          id: null,
          classes: [],
          ariaLabel: null,
          name: null,
          type: null,
          childCount: 0,
          textSample: '',
        };
      }
      let el: Element | null = null;
      try {
        el = document.querySelector(css);
      } catch {
        el = null;
      }
      if (!el) {
        return {
          key,
          tag: 'MISSING',
          role: null,
          id: null,
          classes: [],
          ariaLabel: null,
          name: null,
          type: null,
          childCount: 0,
          textSample: '',
        };
      }
      return {
        key,
        tag: el.tagName.toLowerCase(),
        role: el.getAttribute('role'),
        id: el.id || null,
        classes: Array.from(el.classList),
        ariaLabel: el.getAttribute('aria-label'),
        name: el.getAttribute('name'),
        type: el.getAttribute('type'),
        childCount: el.children.length,
        textSample: sample(el.textContent, 80),
      };
    });
  }, keys);

  return { url: page.url(), elements: raw as ElementSnapshot[] };
}

/** Serialize/parse helpers for the baseline file. */
export function serializeBaseline(fp: Fingerprint): string {
  return JSON.stringify({ version: 1, fingerprint: fp, hash: hashFingerprint(fp) }, null, 2) + '\n';
}

export type BaselineFile = { version: number; fingerprint: Fingerprint; hash: string };

export function parseBaseline(text: string): BaselineFile {
  const parsed = JSON.parse(text) as BaselineFile;
  if (parsed.version !== 1 || !parsed.fingerprint || typeof parsed.hash !== 'string') {
    throw new Error('fingerprint baseline: unrecognised file shape');
  }
  return parsed;
}
