/**
 * forge-bridge — the single-file CLI entry (Node SEA target).
 *
 *   forge-bridge verify [--fill] [--update-baseline]
 *   forge-bridge inspect [--fill]
 *   forge-bridge selftest
 *   forge-bridge version | --help
 *
 * Scope is honest: this is the M0 arena-bridge tooling. The desktop GUI ships
 * with a later milestone; nothing here pretends otherwise.
 */

import { VERSION } from './version';

function help(): void {
  console.log(`forge-bridge v${VERSION} — FORGE arena-bridge (milestone M0)

usage:
  forge-bridge verify [--fill] [--update-baseline]   run the M0 gate (opens Chrome)
  forge-bridge inspect [--fill]                     selector candidate table from the live page
  forge-bridge selftest                             pure-logic tests (no browser, no network)
  forge-bridge version                              print version
  forge-bridge --help                               this text

requires: Google Chrome installed · an LMArena account · close Chrome before verify
          (a browser profile cannot be open in two browsers at once)

risk: LMArena is a third-party service — automating it may violate its terms and
      can get your account terminated; files you open are sent as text to the
      model. FORGE contains no detection evasion. See README in the source tag.`);
}

async function run(): Promise<number> {
  const cmd = process.argv[2];
  switch (cmd) {
    case undefined:
    case '-h':
    case '--help':
      help();
      return 0;
    case '-v':
    case '--version':
    case 'version':
      console.log(VERSION);
      return 0;
    case 'verify': {
      const m = await import('../scripts/verify');
      return m.runVerify();
    }
    case 'inspect': {
      const m = await import('../scripts/inspect');
      await m.runInspect();
      return 0;
    }
    case 'selftest': {
      const m = await import('../scripts/selftest');
      const failed = await m.runSelftest();
      return failed > 0 ? 1 : 0;
    }
    default:
      console.error(`forge-bridge: unknown command '${cmd}'\n`);
      help();
      return 2;
  }
}

run()
  .then((code) => process.exit(code))
  .catch((e) => {
    console.error(`forge-bridge failed: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
    process.exit(1);
  });
