/**
 * scripts/selftest.ts — pure-logic tests for M0. No browser, no network,
 * zero messages to LMArena. Run: npm test
 *
 * Covers: selector partition logic, fingerprint determinism + drift diff,
 * input-limit interpretation, diagnostics dump mechanics, candidate-table shape,
 * baseline parse strictness.
 */

import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { dumpOnFailure } from '../src/diagnostics';
import {
  diffFingerprints,
  hashFingerprint,
  parseBaseline,
  serializeBaseline,
  snapshotToCanonical,
  type Fingerprint,
} from '../src/fingerprint';
import { interpretComposerProbe } from '../src/browser';
import {
  ABSENCE_OK,
  CANDIDATES,
  SELECTOR_KEYS,
  gateStatus,
  isFilled,
  isPlaceholder,
  partition,
  type SelectorMap,
} from '../src/selectors';

let passed = 0;
let failed = 0;

function check(name: string, cond: boolean, detail = ''): void {
  if (cond) {
    passed++;
    console.log(`  ✓ ${name}`);
  } else {
    failed++;
    console.log(`  ✗ ${name}${detail ? ` — ${detail}` : ''}`);
  }
}

function section(title: string): void {
  console.log(`\n${title}`);
}

// ---------------------------------------------------------------- selectors
section('selectors');
check('all keys have candidates', SELECTOR_KEYS.every((k) => CANDIDATES[k].length > 0));
check(
  'ABSENCE_OK only references real keys',
  [...ABSENCE_OK].every((k) => SELECTOR_KEYS.includes(k)),
);
check('checked-in SEL is all placeholders (M0 start state)', gateStatus().placeholders.length === SELECTOR_KEYS.length);

const synthetic: SelectorMap = {} as SelectorMap;
for (const k of SELECTOR_KEYS) synthetic[k] = 'TODO(M0):x';
synthetic.composer = 'textarea';
synthetic.inputCounter = null;
const part = partition(synthetic);
check('partition: filled includes composer', part.filled.includes('composer'));
check('partition: absent includes inputCounter', part.absent.includes('inputCounter'));
check('partition: placeholders excludes filled+absent', !part.placeholders.includes('composer') && !part.placeholders.includes('inputCounter'));
check('isPlaceholder on TODO', isPlaceholder('TODO(M0):composer'));
check('isFilled on real selector', isFilled('textarea[x]'));
check('isFilled false for null', !isFilled(null));

// ------------------------------------------------------------- fingerprint
section('fingerprint');
const mk = (over: Partial<Fingerprint['elements'][number]> = {}, key = 'composer'): Fingerprint => ({
  url: 'https://lmarena.ai/',
  elements: [
    {
      key,
      tag: 'textarea',
      role: null,
      id: null,
      classes: ['a', 'b'],
      ariaLabel: 'Message',
      name: 'message',
      type: null,
      childCount: 0,
      textSample: '',
      ...over,
    },
  ],
});
const fpA = mk();
const fpB = mk();
check('identical snapshots hash identically', hashFingerprint(fpA) === hashFingerprint(fpB));
const shuffledClasses = mk({ classes: ['b', 'a'] });
check('class order does not change the hash', hashFingerprint(fpA) === hashFingerprint(shuffledClasses));
const drifted = mk({ classes: ['a', 'b', 'changed'] });
check('class change changes the hash', hashFingerprint(fpA) !== hashFingerprint(drifted));
const d1 = diffFingerprints(fpA, drifted);
check('diff reports the class change', !d1.same && d1.lines.some((l) => l.includes('classes')));
const missing: Fingerprint = { url: '', elements: [] };
const d2 = diffFingerprints(fpA, missing);
check('diff reports missing element', !d2.same && d2.lines.some((l) => l.includes('missing')));
const d3 = diffFingerprints(fpA, fpA);
check('diff of equals is same with no lines', d3.same && d3.lines.length === 0);
check('canonical form is stable', snapshotToCanonical(fpA) === snapshotToCanonical(shuffledClasses));

const roundTrip = parseBaseline(serializeBaseline(fpA));
check('baseline serialize→parse round-trip', hashFingerprint(roundTrip.fingerprint) === hashFingerprint(fpA));
let threw = false;
try {
  parseBaseline('{"version":2}');
} catch {
  threw = true;
}
check('parseBaseline rejects unknown shape', threw);

// -------------------------------------------------------- input limit probe
section('input-limit interpretation');
const m1 = interpretComposerProbe({ maxlength: 4096, counter: null, probeLength: 0, accepted: 0 });
check('maxlength wins', m1.source === 'maxlength' && m1.limit === 4096);
const m2 = interpretComposerProbe({ maxlength: null, counter: 500, probeLength: 0, accepted: 0 });
check('counter used when no maxlength', m2.source === 'counter' && m2.limit === 500);
const m3 = interpretComposerProbe({ maxlength: null, counter: null, probeLength: 100_000, accepted: 32_768 });
check('truncation detected', m3.source === 'js-truncation' && m3.limit === 32_768);
const m4 = interpretComposerProbe({ maxlength: null, counter: null, probeLength: 100_000, accepted: 100_000 });
check('no cap → explicit none with deferral note', m4.source === 'none' && m4.limit === null && m4.note.includes('deferred'));

// -------------------------------------------------------------- diagnostics
section('diagnostics');
const tmp = mkdtempSync(join(tmpdir(), 'forge-diag-'));
try {
  const res = await dumpOnFailure({ root: tmp, reason: 'unit test / selector gone', extra: { k: 'v' } });
  check('dump dir created', res.ok && res.files.includes('manifest.json'));
  const manifest = JSON.parse(readFileSync(join(res.dir, 'manifest.json'), 'utf8')) as { reason: string };
  check('manifest carries the reason', manifest.reason === 'unit test / selector gone');
  check('dir name slug contains no slashes', !res.dir.includes('unit'));
} finally {
  rmSync(tmp, { recursive: true, force: true });
}

// ------------------------------------------------------------------ summary
console.log(`\nselftest: ${passed} passed, ${failed} failed`);
process.exit(failed > 0 ? 1 : 0);
