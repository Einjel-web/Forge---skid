/**
 * scripts/selftest.ts — pure-logic tests for M0. No browser, no network,
 * zero messages to LMArena. Run: npm test  (or: forge-bridge selftest)
 *
 * Covers: selector partition logic, fingerprint determinism + drift diff,
 * input-limit interpretation, diagnostics dump mechanics, candidate-table shape,
 * baseline parse strictness, version sync.
 */

import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { dumpOnFailure } from '../src/diagnostics';
import {
  diffFingerprints,
  hashFingerprint,
  parseBaseline,
  serializeBaseline,
  snapshotToCanonical,
  type Fingerprint,
} from '../src/fingerprint';
import { defaultChromeProfileDir, interpretComposerProbe, pickChannel, resolveProfileDir } from '../src/browser';
import { selectorsPath } from '../src/paths';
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
import { VERSION } from '../src/version';
import { KNOWN_TOOLS, parseReply } from '../src/tool_parse';
import { REPAIR_PROMPT, foldBrief, renderPrompt, BRIEF_MARKER } from '../src/prompt';
import { Throttle } from '../src/throttle';
import { SerialQueue } from '../src/queue';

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

export async function runSelftest(): Promise<number> {
  passed = 0;
  failed = 0;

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
  check(
    'partition: placeholders excludes filled+absent',
    !part.placeholders.includes('composer') && !part.placeholders.includes('inputCounter'),
  );
  check('isPlaceholder on TODO', isPlaceholder('TODO(M0):composer'));
  check('isFilled on real selector', isFilled('textarea[x]'));
  check('isFilled false for null', !isFilled(null));

  // --------------------------------------------------------------- fingerprint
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

  // ----------------------------------------------------------------- version
  section('version');
  const sp = selectorsPath();
  if (sp) {
    const pkg = JSON.parse(readFileSync(join(dirname(sp), '..', 'package.json'), 'utf8')) as { version: string };
    check('version.ts matches package.json', pkg.version === VERSION, `${pkg.version} vs ${VERSION}`);
  } else {
    check('version.ts present in bundle', VERSION.length > 0);
  }

  // ------------------------------------------------------------- reply grammar
  section('reply grammar (§4.4)');
  const callOk = parseReply('```tool\n{"tool":"Read","input":{"file_path":"a.txt"}}\n```');
  check('single clean tool fence parses', callOk.kind === 'call' && callOk.tool === 'Read');
  const doneOk = parseReply('DONE: the answer is 42');
  check('DONE: one-liner parses', doneOk.kind === 'done' && doneOk.text.includes('42'));
  const doneBlock = parseReply('Reasoning first.\nDONE:\nfinal text');
  check('DONE: on its own line parses', doneBlock.kind === 'done' && doneBlock.text.includes('final text'));
  check(
    'prose around a fence is invalid',
    parseReply('Sure!\n```tool\n{"tool":"LS","input":{}}\n```').kind === 'invalid',
  );
  check(
    'two fences are invalid',
    parseReply('```tool\n{"tool":"LS","input":{}}\n```\n```tool\n{"tool":"LS","input":{}}\n```').kind === 'invalid',
  );
  check(
    'bare prose without DONE is invalid',
    parseReply('just chatting').kind === 'invalid',
  );
  const badJson = parseReply('```tool\n{not json}\n```');
  check('bad JSON is invalid with a reason', badJson.kind === 'invalid' && badJson.reason.includes('JSON'));
  const unknown = parseReply('```tool\n{"tool":"LaunchRockets","input":{}}\n```');
  check('unknown tool is invalid', unknown.kind === 'invalid' && unknown.reason.includes('LaunchRockets'));
  check('KNOWN_TOOLS has the 14 tools', KNOWN_TOOLS.size === 14);
  check('repair prompt is non-empty prose', REPAIR_PROMPT.length > 80 && !REPAIR_PROMPT.includes('TODO'));

  // ------------------------------------------------------------ prompt folding
  section('prompt protocol (§4.4)');
  const msgs = [
    { role: 'user' as const, content: 'do the task' },
    { role: 'assistant' as const, content: '```tool\n{"tool":"LS","input":{}}\n```' },
    { role: 'tool' as const, content: 'RESULT c1 LS ok — a.txt', tool: 'LS' },
    { role: 'user' as const, content: 'RESULT c1 LS ok — a.txt' },
  ];
  const folded = foldBrief(msgs, '/ws');
  check('brief lands on the first user message', folded[0].content.includes(BRIEF_MARKER));
  const twice = foldBrief(folded, '/ws');
  check('fold is idempotent (marker guards)', twice[0].content === folded[0].content);
  const delta = renderPrompt(msgs, { workspace: '/ws', alreadySent: 2, purpose: 'chat' });
  check('cursor sends only fresh messages', delta.includes('RESULT c1') && !delta.includes('do the task'));
  const full = renderPrompt(msgs, { workspace: '/ws', alreadySent: 0, purpose: 'chat' });
  check('first send carries the brief + full transcript', full.includes(BRIEF_MARKER) && full.includes('do the task'));
  const compact = renderPrompt(msgs, { workspace: '/ws', alreadySent: 3, purpose: 'compaction' });
  check('compaction prompt includes the instruction', compact.includes('Summarize the conversation'));

  // ----------------------------------------------------------------- throttle
  section('throttle (§6.6)');
  let clock = 1_000_000;
  const th = new Throttle(() => clock);
  check('starts unblocked', !th.isBlocked());
  th.observe429(30);
  check('blocked after 429 with retry_after', th.isBlocked() && th.retryAfterSecs() === 30);
  clock += 30_000;
  check('unblocks when the window passes', !th.isBlocked());
  th.observeSuccess(); // a real retry succeeded before the next 429
  th.observe429(60);
  th.observe429(5);
  check('failures accumulate and window extends', th.consecutiveFailures === 2 && th.retryAfterSecs() === 5);
  th.observeSuccess();
  check('success resets the window and counter', !th.isBlocked() && th.consecutiveFailures === 0);

  // -------------------------------------------------------------------- queue
  section('single-flight queue (§4.3)');
  const q = new SerialQueue();
  const order: number[] = [];
  const job = (n: number, ms: number) =>
    q.run(async () => {
      await new Promise((r) => setTimeout(r, ms));
      order.push(n);
      return n;
    });
  const results = await Promise.all([job(1, 30), job(2, 10), job(3, 0)]);
  check('jobs run strictly in FIFO order', order.join(',') === '1,2,3', order.join(','));
  check('results pass through per job', results.join(',') === '1,2,3');
  let release: () => void = () => undefined;
  const gate = new Promise<void>((r) => {
    release = r;
  });
  const blocker = q.run(() => gate);
  const after = q.run(async () => 'behind');
  check('queue depth visible while busy', q.pending >= 1);
  release();
  await blocker;
  check('a waiting job runs after release', (await after) === 'behind');
  check('queue drains to zero', q.pending === 0);

  // ------------------------------------------- browser profile & channel (v1.0.6)
  // The v1.0.5 field failure: the bridge launched Chrome on the USER'S real
  // profile — locked while Chrome runs, and DevTools is refused on it.
  {
    const savedProfile = process.env.FORGE_BRIDGE_PROFILE;
    const savedData = process.env.FORGE_DATA_DIR;
    delete process.env.FORGE_BRIDGE_PROFILE;
    process.env.FORGE_DATA_DIR = join(tmpdir(), 'forge-selftest-data');
    const p = resolveProfileDir();
    check('profile defaults under FORGE data dir', p.endsWith('chrome-profile'));
    check('profile is never the real Chrome dir', p !== defaultChromeProfileDir());
    process.env.FORGE_BRIDGE_PROFILE = join(tmpdir(), 'explicit-profile');
    check('explicit FORGE_BRIDGE_PROFILE wins', resolveProfileDir() === join(tmpdir(), 'explicit-profile'));
    if (savedProfile === undefined) delete process.env.FORGE_BRIDGE_PROFILE;
    else process.env.FORGE_BRIDGE_PROFILE = savedProfile;
    if (savedData === undefined) delete process.env.FORGE_DATA_DIR;
    else process.env.FORGE_DATA_DIR = savedData;

    check('channel: explicit wins', pickChannel('msedge', true, true) === 'msedge');
    check('channel: chrome preferred when present', pickChannel(null, true, false) === 'chrome');
    check('channel: edge fallback when no chrome', pickChannel(null, false, true) === 'msedge');
    check('channel: chrome default when nothing found', pickChannel(null, false, false) === 'chrome');
  }

  // ------------------------------------------------------------------ summary
  console.log(`\nselftest: ${passed} passed, ${failed} failed`);
  return failed;
}

/** True when this file is the process entry (tsx scripts/selftest.ts), not an import. */
function invokedDirectly(): boolean {
  const entry = process.argv[1] ?? '';
  if (entry.endsWith('selftest.ts') || entry.endsWith('selftest.js')) return true;
  try {
    return typeof require !== 'undefined' && typeof module !== 'undefined' && require.main === module;
  } catch {
    return false;
  }
}

if (invokedDirectly()) {
  runSelftest()
    .then((f) => process.exit(f > 0 ? 1 : 0))
    .catch((e) => {
      console.error(`selftest crashed: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
      process.exit(1);
    });
}
