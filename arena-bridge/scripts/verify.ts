/**
 * scripts/verify.ts — the M0 gate (§10).
 *
 *   npm run verify                 run the gate
 *   npm run verify -- --fill       apply confident selector suggestions first
 *   npm run verify -- --update-baseline
 *                                  (re)write the fingerprint baseline after review
 *
 * Gate items, in order:
 *   1. launch (real Chrome, real profile) → login survives a fresh open
 *   2. every SEL field filled and semantically matching the live DOM
 *   3. chat mode forced 5× with zero vote controls visible
 *   4. input limit measured (client-side; zero messages sent)
 *   5. Agent Mode existence recorded with evidence
 *   6. fingerprint captured → baseline created or drift reported
 *
 * All six green → BENCHMARK.md is written with measured values only, exit 0.
 * Any red → consolidated remediation, a diagnostics dump when a page is
 * available, exit 1. Nothing is silent (§0.8).
 */

import { existsSync, mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname } from 'node:path';
import {
  ARENA_ORIGIN,
  BridgeLaunchError,
  detectAgentMode,
  forceChatMode,
  launchBridgeBrowser,
  measureInputLimit,
  probeCandidates,
  probeLogin,
  waitForLogin,
  type BridgeBrowser,
  type InputLimit,
} from '../src/browser';
import { dumpOnFailure } from '../src/diagnostics';
import {
  captureFingerprint,
  diffFingerprints,
  hashFingerprint,
  parseBaseline,
  serializeBaseline,
} from '../src/fingerprint';
import { baselinePath, benchmarkPath, diagnosticsRoot } from '../src/paths';
import { SELECTOR_KEYS, gateStatus, isPlaceholder, loadSel } from '../src/selectors';
import { applyConfidentSuggestions, pickSuggestion } from './inspect-lib';

type StepResult = { id: string; label: string; pass: boolean; detail: string };
const steps: StepResult[] = [];

function record(id: string, label: string, pass: boolean, detail: string): void {
  steps.push({ id, label, pass, detail });
  console.log(`  ${pass ? '✓' : '✗'} ${label}`);
  console.log(`      ${detail}\n`);
}

function banner(text: string): void {
  console.log(`\n${'─'.repeat(66)}\n${text}\n${'─'.repeat(66)}`);
}

export async function runVerify(): Promise<number> {
  const fillFirst = process.argv.includes('--fill');
  const updateBaseline = process.argv.includes('--update-baseline');

  console.log('FORGE · arena-bridge — M0 gate (§10)');

  // ------------------------------------------------------------------ step 1
  banner('Step 1/6 · launch + login survives fresh open');
  let browser: BridgeBrowser;
  try {
    browser = await launchBridgeBrowser();
  } catch (e) {
    if (e instanceof BridgeLaunchError) {
      console.error(`  ✗ ${e.message}`);
      console.error(`    remediation: ${e.remediation}`);
      return 1;
    }
    throw e;
  }

  try {
    await browser.page.goto(ARENA_ORIGIN, { waitUntil: 'domcontentloaded', timeout: 45_000 });
    let login = await probeLogin(browser.page);
    if (!login.state) {
      console.log('  Not logged in yet — log in inside the Chrome window (waiting up to 180 s)…');
      login = await waitForLogin(browser.page, 180_000);
    }
    if (!login.state) {
      record('login', 'login state', false, `still logged out after wait (${login.method}: ${login.details})`);
      console.log('Log into lmarena.ai in the Chrome window, then re-run verify.');
      return report(false);
    }
    const firstMethod = login.method;
    await browser.close();

    // Fresh open — the same profile must still be authenticated.
    browser = await launchBridgeBrowser();
    await browser.page.goto(ARENA_ORIGIN, { waitUntil: 'domcontentloaded', timeout: 45_000 });
    const again = await probeLogin(browser.page);
    record(
      'login-survival',
      'login survives fresh open',
      again.state,
      `first: ${firstMethod} · after relaunch: ${again.method} (${again.details})`,
    );
    if (!again.state) {
      const dump = await dumpOnFailure({ root: diagnosticsRoot(), reason: 'm0-login-not-persistent', page: browser.page });
      console.log(`  diagnostics: ${dump.ok ? dump.dir : 'dump failed'}`);
      return report(false);
    }

    if (fillFirst) {
      const applied = await applyConfidentSuggestions(browser.page);
      console.log(`  --fill applied: ${applied.length > 0 ? applied.join(' · ') : 'nothing confident'}\n`);
    }

    // ---------------------------------------------------------------- step 2
    banner('Step 2/6 · selectors — every field matches the live DOM');
    const sel = loadSel();
    const status = gateStatus(sel);
    const mismatches: string[] = [];
    const placeholderSuggestions: string[] = [];

    for (const key of SELECTOR_KEYS) {
      const value = sel[key];
      if (isPlaceholder(value)) {
        const probes = await probeCandidates(browser.page, key);
        const s = pickSuggestion(probes, key);
        const human =
          s.kind === 'css'
            ? `${s.css} (${s.confidence}${s.unique ? ', unique' : `, ${s.count} matches`})`
            : s.kind === 'absent'
              ? 'null (verified absent)'
              : 'no suggestion — inspect manually';
        placeholderSuggestions.push(`${key} → ${human}`);
        continue;
      }
      if (value === null) {
        // Verified-absent answers must still agree with the live page.
        if (key === 'agentModeControl') {
          const agent = await detectAgentMode(browser.page);
          if (agent.exists) {
            mismatches.push(`agentModeControl marked null but page shows: ${agent.evidence.join(' | ')}`);
          }
        } else if (key === 'inputCounter') {
          const probes = await probeCandidates(browser.page, key);
          if (probes.some((p) => p.count > 0)) {
            mismatches.push('inputCounter marked null but a counter-like element exists');
          }
        }
        continue;
      }
      // Filled: semantic check — resolved, and visible where visibility is required.
      const count = await browser.page.locator(value).count().catch(() => 0);
      if (count === 0) {
        mismatches.push(`${key}: selector matches 0 elements (${value})`);
        continue;
      }
      const needsVisibility = key !== 'inputCounter' && key !== 'agentModeControl';
      if (needsVisibility) {
        const visible = await browser.page.locator(value).first().isVisible({ timeout: 2000 }).catch(() => false);
        if (!visible) mismatches.push(`${key}: selector matches but is not visible (${value})`);
      }
      if (key === 'loggedInMarker') {
        const visible = await browser.page.locator(value).first().isVisible({ timeout: 2000 }).catch(() => false);
        if (!visible) mismatches.push('loggedInMarker filled but not visible while logged in');
      }
    }

    const selectorPass = status.placeholders.length === 0 && mismatches.length === 0;
    const detailParts = [
      `${status.filled.length} filled · ${status.absent.length} verified-absent · ${status.placeholders.length} placeholder`,
      ...placeholderSuggestions,
      ...mismatches.map((m) => `MISMATCH: ${m}`),
    ];
    record('selectors', 'selectors gate', selectorPass, detailParts.join('\n      '));

    if (!selectorPass) {
      const dump = await dumpOnFailure({
        root: diagnosticsRoot(),
        reason: 'm0-selector-gate',
        page: browser.page,
        extra: { placeholders: status.placeholders, mismatches },
      });
      console.log(
        `  diagnostics: ${dump.ok ? dump.dir : 'dump failed (see warnings above)'}\n` +
          '  Fill the fields: npm run inspect   (then: npm run inspect -- --fill, or edit src/selectors.ts by hand)',
      );
    }

    // ---------------------------------------------------------------- step 3
    banner('Step 3/6 · chat mode forced 5× — zero vote controls');
    let chatPass = true;
    const chatDetails: string[] = [];
    for (let i = 1; i <= 5 && chatPass; i++) {
      const r = await forceChatMode(browser.page);
      chatDetails.push(`run ${i}: ${r.outcome} — ${r.details}`);
      if (r.outcome === 'bridge-battle-mode' || r.outcome === 'chat-tab-not-found') chatPass = false;
    }
    record('chat-force', 'chat mode forced 5×', chatPass, chatDetails.join('\n      '));
    if (!chatPass) {
      await dumpOnFailure({ root: diagnosticsRoot(), reason: 'm0-chat-force', page: browser.page, extra: { chatDetails } });
    }

    // ---------------------------------------------------------------- step 4
    banner('Step 4/6 · input limit measured (client-side, zero messages sent)');
    const limit = await measureInputLimit(browser.page);
    const limitPass = limit.source !== 'skipped';
    record(
      'input-limit',
      'input limit measured',
      limitPass,
      `source=${limit.source} · limit=${limit.limit ?? 'none'} · ${limit.note}`,
    );

    // ---------------------------------------------------------------- step 5
    banner('Step 5/6 · Agent Mode existence (§5 — recorded, not assumed)');
    const agent = await detectAgentMode(browser.page);
    const agentEvidence =
      agent.evidence.length > 0 ? agent.evidence.join(' | ') : 'no agent-mode control found in visible controls';
    record(
      'agent-mode',
      'Agent Mode probed',
      true, // the probe itself is the gate; the yes/no is the recorded result
      `exists=${agent.exists} · evidence: ${agentEvidence}${agent.suggestedCss ? ` · suggested: ${agent.suggestedCss}` : ''}`,
    );

    // ---------------------------------------------------------------- step 6
    banner('Step 6/6 · fingerprint baseline');
    const fp = await captureFingerprint(browser.page);
    const hash = hashFingerprint(fp);
    let fpPass = true;
    let fpDetail = '';
    const baselineFile = baselinePath();
    if (!existsSync(baselineFile) || updateBaseline) {
      const isNew = !existsSync(baselineFile);
      mkdirSync(dirname(baselineFile), { recursive: true });
      writeFileSync(baselineFile, serializeBaseline(fp), 'utf8');
      fpDetail = `${isNew ? 'created' : 'rewritten (--update-baseline)'} · sha256 ${hash} · ${fp.elements.length} elements`;
    } else {
      const baseline = parseBaseline(readFileSync(baselineFile, 'utf8'));
      const diff = diffFingerprints(baseline.fingerprint, fp);
      if (diff.same) {
        fpDetail = `matches baseline · sha256 ${hash}`;
      } else {
        fpPass = false;
        fpDetail = `DRIFT vs baseline ${baseline.hash.slice(0, 12)} → ${hash.slice(0, 12)}:\n      ${diff.lines.join('\n      ')}\n      If the UI change is expected: review, then npm run verify -- --update-baseline`;
        await dumpOnFailure({
          root: diagnosticsRoot(),
          reason: 'm0-fingerprint-drift',
          page: browser.page,
          fingerprintDiff: diff.lines,
        });
      }
    }
    record('fingerprint', 'fingerprint baseline', fpPass, fpDetail);

    const allPass = steps.every((s) => s.pass);
    let benchmarkNote = '';
    if (allPass) {
      const bp = benchmarkPath();
      if (bp) {
        writeBenchmark(bp, { agentExists: agent.exists, agentEvidence, limit, loginMethod: firstMethod, hash });
      } else {
        benchmarkNote = 'note: not inside a FORGE checkout — BENCHMARK.md not written (results printed above)';
      }
    }
    return report(allPass, allPass, benchmarkNote);
  } finally {
    await browser.close().catch(() => undefined);
  }
}

function report(allPass: boolean, benchmarkWritten = false, note = ''): number {
  banner(allPass ? 'M0 GATE: PASS' : 'M0 GATE: FAIL');
  for (const s of steps) console.log(`  ${s.pass ? '✓' : '✗'} ${s.id.padEnd(16)} ${s.label}`);
  if (!allPass) {
    console.log('\nRemediation for the red items is printed above with each step.');
    console.log('Dumps (when produced): .diagnostics/<timestamp>/');
    return 1;
  }
  if (benchmarkWritten) console.log('\nBENCHMARK.md updated with measured values.');
  if (note) console.log(`\n${note}`);
  console.log('M0 complete — M1 may start.');
  return 0;
}

function writeBenchmark(
  path: string,
  r: {
  agentExists: boolean;
  agentEvidence: string;
  limit: InputLimit;
  loginMethod: string;
  hash: string;
}): void {
  const ts = new Date().toISOString();
  const rows = steps.map(
    (s) => `| ${s.label} | ${s.pass ? 'pass' : 'FAIL'} | ${s.detail.replace(/\n\s*/g, ' · ')} |`,
  );
  const section = [
    '',
    `## M0 — ${ts}`,
    '',
    '| gate item | result | measured detail |',
    '|---|---|---|',
    ...rows,
    '',
    `- login probe method: ${r.loginMethod}`,
    `- Agent Mode: **${r.agentExists ? 'yes' : 'no'}** — ${r.agentEvidence}`,
    `- input limit: ${r.limit.limit ?? 'none client-side'} (source: ${r.limit.source}) — ${r.limit.note}`,
    `- fingerprint baseline sha256: ${r.hash}`,
    '',
  ].join('\n');

  const header = existsSync(path)
    ? readFileSync(path, 'utf8')
    : '# BENCHMARK\n\nMeasured values only — written by `arena-bridge/scripts/verify.ts`. Nothing here is assumed.\n';

  // Replace a previous M0 section if one exists (re-runs stay current).
  const withoutOld = header.replace(/\n## M0 — [^\n]*\n[\s\S]*?(?=\n## |\n*$)/, '\n');
  writeFileSync(path, withoutOld.trimEnd() + '\n' + section, 'utf8');
}

/** True when this file is the process entry (tsx scripts/verify.ts), not an import. */
function invokedDirectly(): boolean {
  const entry = process.argv[1] ?? '';
  if (entry.endsWith('verify.ts') || entry.endsWith('verify.js')) return true;
  try {
    return typeof require !== 'undefined' && typeof module !== 'undefined' && require.main === module;
  } catch {
    return false;
  }
}

if (invokedDirectly()) {
  runVerify()
    .then((code) => process.exit(code))
    .catch((e) => {
      console.error(`verify crashed: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
      console.error('This is a FORGE bug, not a LMArena state — the failure is observable; fix and re-run.');
      process.exit(1);
    });
}
