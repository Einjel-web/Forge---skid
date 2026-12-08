/**
 * scripts/inspect.ts — M0 fill helper.
 *
 * Opens the real Chrome profile against lmarena.ai, probes every SEL field's
 * candidate table against the live DOM, and prints what it found:
 *
 *   npm run inspect             report only — nothing is written
 *   npm run inspect -- --fill   apply HIGH-confidence, exactly-one matches (and
 *                               verified-absent `null` answers) into src/selectors.ts
 *
 * Sends zero messages to LMArena: it only reads the page.
 */

import { readFileSync } from 'node:fs';
import {
  ARENA_ORIGIN,
  BridgeLaunchError,
  detectAgentMode,
  launchBridgeBrowser,
  probeCandidates,
  probeLogin,
  type CandidateProbe,
} from '../src/browser';
import { selectorsPath } from '../src/paths';
import { CANDIDATES, SELECTOR_KEYS, isPlaceholder, loadSel, type SelectorKey } from '../src/selectors';
import {
  applyConfidentSuggestions,
  currentLiteral,
  formatSuggestion,
  pickSuggestion,
  type Suggestion,
} from './inspect-lib';

function printCandidates(key: SelectorKey, probes: CandidateProbe[]): void {
  const cands = CANDIDATES[key];
  for (let i = 0; i < cands.length; i++) {
    const c = cands[i];
    const p = probes[i];
    const mark = p.count > 0 ? '✓' : '·';
    const sug = p.suggestedCss ? ` → ${p.suggestedCss}` : '';
    const sample = p.samples[0]?.text ? `  e.g. "${p.samples[0].text}"` : '';
    console.log(`      ${mark} [${c.match}] ${c.css}${c.textRe ? `  text~/${c.textRe}/` : ''}  ×${p.count}${sug}${sample}`);
  }
}

export async function runInspect(): Promise<void> {
  const fill = process.argv.includes('--fill');

  console.log('inspect — M0 selector fill helper (zero messages sent to LMArena)\n');

  const browser = await launchBridgeBrowser().catch((e) => {
    if (e instanceof BridgeLaunchError) {
      console.error(`launch failed: ${e.message}`);
      console.error(`remediation: ${e.remediation}`);
      process.exit(1);
    }
    throw e;
  });

  try {
    await browser.page.goto(ARENA_ORIGIN, { waitUntil: 'domcontentloaded', timeout: 45_000 });
    const login = await probeLogin(browser.page);
    console.log(`page: ${browser.page.url()}`);
    console.log(`login: ${login.state ? 'logged in' : 'NOT logged in'} (method: ${login.method} — ${login.details})`);
    if (!login.state) {
      console.log('→ log in inside the Chrome window, then re-run npm run inspect.\n');
    }

    console.log('\nCandidate table per SEL field (confidence · matches):\n');
    const suggestions = new Map<SelectorKey, Suggestion>();
    const sel = loadSel();

    for (const key of SELECTOR_KEYS) {
      const probes = await probeCandidates(browser.page, key);
      const s = pickSuggestion(probes, key);
      suggestions.set(key, s);
      const value = sel[key];
      const state = value === null ? 'null (absent)' : isPlaceholder(value) ? 'placeholder' : String(value);
      console.log(`  ${key}  [current: ${state}]`);
      printCandidates(key, probes);
      console.log(`      suggestion: ${formatSuggestion(s)}\n`);
    }

    // Agent-mode evidence is recorded regardless of the selector state.
    const agent = await detectAgentMode(browser.page);
    console.log(`Agent Mode control: ${agent.exists ? 'FOUND' : 'not found'}`);
    for (const e of agent.evidence) console.log(`    ${e}`);
    console.log('');

    if (!fill) {
      console.log('No changes written. Re-run with --fill to apply high-confidence suggestions.');
      return;
    }

    const applied = await applyConfidentSuggestions(browser.page);
    if (applied.length > 0) {
      console.log(`Applied ${applied.length} answer(s) to src/selectors.ts:`);
      for (const a of applied) console.log(`    ${a}`);
    } else {
      console.log('Nothing confident to apply — every remaining field needs a manual look.');
    }

    // The in-memory map is stale after a write — read the file back for truth.
    const sp = selectorsPath();
    const sourceAfter = sp ? readFileSync(sp, 'utf8') : null;
    const left = sourceAfter
      ? SELECTOR_KEYS.filter((k) => {
          const raw = currentLiteral(sourceAfter, k);
          return raw !== undefined && raw.startsWith("'TODO");
        })
      : [];
    if (left.length > 0) {
      console.log('\nStill placeholders (edit src/selectors.ts by hand, guided by the table above):');
      for (const k of left) {
        console.log(`    ${k}: ${formatSuggestion(suggestions.get(k) ?? { kind: 'none', reason: 'n/a' })}`);
      }
    }
    console.log('\nNext: npm run verify');
  } finally {
    await browser.close();
  }
}

/** True when this file is the process entry (tsx scripts/inspect.ts), not an import. */
function invokedDirectly(): boolean {
  const entry = process.argv[1] ?? '';
  if (entry.endsWith('inspect.ts') || entry.endsWith('inspect.js')) return true;
  try {
    return typeof require !== 'undefined' && typeof module !== 'undefined' && require.main === module;
  } catch {
    return false;
  }
}

if (invokedDirectly()) {
  runInspect().catch((e) => {
    console.error(`inspect failed: ${e instanceof Error ? e.message : String(e)}`);
    process.exit(1);
  });
}
