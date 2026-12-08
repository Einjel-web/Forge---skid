/**
 * forge-bridge — the single-file CLI entry (Node SEA target).
 *
 *   forge-bridge verify [--fill] [--update-baseline]
 *   forge-bridge inspect [--fill]
 *   forge-bridge selftest
 *   forge-bridge version | --help
 *
 * `serve` is the long-running bridge the FORGE runtime supervises (§2/§4):
 * hono + playwright + zod, loopback only, single-flight chat.
 */

import { createInterface } from 'node:readline';
import { VERSION } from './version';

/**
 * Exit with `code` — but on an interactive console, show the message first and
 * wait for Enter so a double-clicked window never flashes away with the only
 * copy of the error. Pipes and CI (stdin/stdout not TTY) exit immediately.
 */
function pauseThenExit(code: number): Promise<never> {
  const canPause =
    !process.env.FORGE_NO_PAUSE && process.stdin.isTTY === true && process.stdout.isTTY === true;
  if (canPause) {
    console.log('\nPress Enter to exit...');
    const rl = createInterface({ input: process.stdin });
    rl.once('line', () => {
      rl.close();
      process.exit(code);
    });
    return new Promise(() => undefined); // resolves only via process.exit above
  }
  process.exit(code);
  return new Promise(() => undefined);
}

// Crash guard for tsx/source runs (the SEA banner installs its own first and
// sets this flag, so the packaged exe never doubles up).
const crashGuardFlag = globalThis as typeof globalThis & { __forgeCrashGuard?: boolean };
if (!crashGuardFlag.__forgeCrashGuard) {
  crashGuardFlag.__forgeCrashGuard = true;
  process.on('uncaughtException', (e) => {
    console.error(`forge-bridge crashed (uncaught): ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
    void pauseThenExit(1);
  });
  process.on('unhandledRejection', (e) => {
    console.error(`forge-bridge crashed (unhandled rejection): ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
    void pauseThenExit(1);
  });
}

function help(): void {
  console.log(`forge-bridge v${VERSION} — FORGE arena-bridge

usage:
  forge-bridge serve [--port N]                     run the bridge server (default 127.0.0.1:20140)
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
      // Double-click / bare invocation: show help and keep the window open.
      help();
      await pauseThenExit(0);
      return 0;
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
    case 'serve': {
      // The long-running bridge the runtime supervises (§2): hono on
      // 127.0.0.1, node:http adapter, single-flight chat.
      const { createApp, createBridgeCtx } = await import('./server');
      const { serveHono } = await import('./node_http');
      const portArg = process.argv.indexOf('--port');
      const port = portArg >= 0 ? Number(process.argv[portArg + 1]) : Number(process.env.FORGE_BRIDGE_PORT ?? 20140);
      if (!Number.isInteger(port) || port <= 0 || port > 65535) {
        console.error(`forge-bridge serve: invalid --port '${process.argv[portArg + 1] ?? ''}'`);
        return 2;
      }
      const ctx = createBridgeCtx();
      const app = createApp(ctx);
      const server = await serveHono(port, app);
      console.log(`forge-bridge: serving http://127.0.0.1:${port} (pid ${process.pid})`);
      const shutdown = () => {
        server.close(() => process.exit(0));
        setTimeout(() => process.exit(0), 2000).unref();
      };
      process.on('SIGINT', shutdown);
      process.on('SIGTERM', shutdown);
      // Park forever; the crash guard reports any late failure.
      await new Promise(() => undefined);
      return 0;
    }
    default:
      console.error(`forge-bridge: unknown command '${cmd}'\n`);
      help();
      return 2;
  }
}

run()
  .then((code) => process.exit(code))
  .catch(async (e) => {
    console.error(`forge-bridge failed: ${e instanceof Error ? (e.stack ?? e.message) : String(e)}`);
    await pauseThenExit(1);
  });
