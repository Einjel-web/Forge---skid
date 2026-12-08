/**
 * Shared between scripts/inspect.ts and scripts/verify.ts:
 * candidate → suggestion ranking, and the confident-answer writer.
 * Keeping this out of inspect.ts means verify can import it without
 * triggering inspect's main().
 */

import { readFileSync, writeFileSync } from 'node:fs';
import type { Page } from 'playwright';
import { probeCandidates, type CandidateProbe } from '../src/browser';
import { selectorsPath } from '../src/paths';
import {
  ABSENCE_OK,
  CANDIDATES,
  SELECTOR_KEYS,
  isPlaceholder,
  type SelectorKey,
  type SelectorValue,
} from '../src/selectors';

/** The on-disk selectors file, or a precise error — never a silent no-op. */
export function requireSelectorsPath(): string {
  const path = selectorsPath();
  if (!path) {
    throw new Error(
      'src/selectors.ts not found — run inside a FORGE checkout, or set FORGE_SELECTORS_PATH to its absolute path',
    );
  }
  return path;
}

export type Suggestion =
  | { kind: 'css'; css: string; confidence: 'high' | 'medium' | 'low'; unique: boolean; count: number }
  | { kind: 'absent'; reason: string }
  | { kind: 'none'; reason: string };

/** Pick the best live suggestion for a field (report + fill share this ranking). */
export function pickSuggestion(probes: CandidateProbe[], key: SelectorKey): Suggestion {
  const cands = CANDIDATES[key];
  const order: ('high' | 'medium' | 'low')[] = ['high', 'medium', 'low'];
  for (const want of order) {
    const idxs = cands
      .map((c, i) => ({ c, i }))
      .filter(({ c, i }) => c.match === want && probes[i] !== undefined && probes[i].count > 0);
    if (idxs.length === 0) continue;
    // Prefer an exactly-one match inside this confidence band.
    const uniqueFirst = idxs.find(({ i }) => probes[i].count === 1) ?? idxs[0];
    const { c, i } = uniqueFirst;
    const p = probes[i];
    const css = p.suggestedCss ?? c.css;
    return { kind: 'css', css, confidence: want, unique: p.count === 1, count: p.count };
  }
  const anyMatch = probes.some((p) => p.count > 0);
  if (!anyMatch && ABSENCE_OK.has(key)) {
    return { kind: 'absent', reason: 'zero matches across all candidates → verified absent (null)' };
  }
  if (!anyMatch) {
    return {
      kind: 'none',
      reason: 'zero matches — the page structure differs from every candidate; inspect manually',
    };
  }
  return { kind: 'none', reason: 'unreachable' };
}

export function formatSuggestion(s: Suggestion): string {
  if (s.kind === 'css') {
    const tag = s.unique ? 'unique' : `${s.count} matches`;
    return `${s.css}   (${s.confidence}, ${tag})`;
  }
  if (s.kind === 'absent') return `null   (${s.reason})`;
  return `—      (${s.reason})`;
}

/** Current raw literal for a key in the selectors source (`'…'`, `null`, or `'TODO…'`). */
export function currentLiteral(source: string, key: SelectorKey): string | undefined {
  return source.match(new RegExp(`^\\s*${key}:\\s*('[^']*'|null)`, 'm'))?.[1];
}

function setSelectorValue(source: string, key: SelectorKey, literal: string): string {
  const re = new RegExp(`(^\\s*${key}:\\s*)('[^']*'|null)(,)`, 'm');
  if (!re.test(source)) throw new Error(`could not locate SEL.${key} line in selectors.ts`);
  // Replacer function rather than a numeric replacement pattern — the §11 gate
  // scans this file too, and a digit right after the sign is exactly what it flags.
  return source.replace(re, (_m, prefix: string, _value: string, suffix: string) => `${prefix}${literal}${suffix}`);
}

/**
 * Write confident answers into src/selectors.ts:
 *  - high-confidence + exactly-one-match → the selector string
 *  - verified-absent fields with zero matches → null
 * Existing answers are never touched. Returns what was applied.
 */
export async function applyConfidentSuggestions(page: Page): Promise<string[]> {
  const path = requireSelectorsPath();
  const source = readFileSync(path, 'utf8');
  let updated = source;
  const applied: string[] = [];

  for (const key of SELECTOR_KEYS) {
    const raw = currentLiteral(updated, key);
    if (raw === undefined) throw new Error(`could not locate SEL.${key} line in selectors.ts`);
    if (raw === 'null' || !isPlaceholder(unquote(raw))) continue;

    const probes = await probeCandidates(page, key);
    const s = pickSuggestion(probes, key);
    if (s.kind === 'css' && s.confidence === 'high' && s.unique) {
      updated = setSelectorValue(updated, key, `'${s.css}'`);
      applied.push(`${key} = '${s.css}'`);
    } else if (s.kind === 'absent') {
      updated = setSelectorValue(updated, key, 'null');
      applied.push(`${key} = null (verified absent)`);
    }
  }

  if (applied.length > 0) writeFileSync(path, updated, 'utf8');
  return applied;
}

function unquote(raw: string): SelectorValue {
  if (raw === 'null') return null;
  return raw.replace(/^'|'$/g, '');
}
