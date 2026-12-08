#!/usr/bin/env node
/**
 * Single Executable build (Node SEA).
 *
 *   node scripts/build-sea.mjs
 *
 * 1. bundles src/cli.ts → dist/cli.cjs   (esbuild, everything inlined)
 * 2. generates the SEA blob              (node --experimental-sea-config)
 * 3. copies the running node binary      (dist/forge-bridge[.exe])
 * 4. injects the blob                    (postject + sentinel fuse)
 *
 * Run it with the same Node major you target (CI: Node 22 on windows-latest).
 * import.meta is fine HERE — this script runs under plain node, never bundled.
 */

import { execFileSync } from 'node:child_process';
import { chmodSync, copyFileSync, existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { buildSync } from 'esbuild';

const require = createRequire(import.meta.url);
const HERE = dirname(fileURLToPath(import.meta.url));
const PKG_ROOT = join(HERE, '..');
const DIST = join(PKG_ROOT, 'dist');
const pkg = JSON.parse(readFileSync(join(PKG_ROOT, 'package.json'), 'utf8'));

const isWin = process.platform === 'win32';
const OUT_NAME = isWin ? 'forge-bridge.exe' : 'forge-bridge';
const OUT_PATH = join(DIST, OUT_NAME);
const BLOB = join(DIST, 'cli.blob');
const SEA_CONFIG = join(DIST, 'sea-config.json');
const FUSE = 'NODE_SEA_FUSE_fce680ab2cc467b6e072b8b5df1996b2';

console.log(`build-sea: v${pkg.version} · node ${process.version} · ${process.platform}-${process.arch}`);

// Playwright computes file paths from __dirname at runtime
// (packageRoot = join(__dirname, "..") → package.json, browsers.json, …).
// Inside the bundle __dirname is the bundle's location, so those paths are
// wrong; inside a SEA, plain require() cannot load files at all
// (ERR_UNKNOWN_BUILTIN_MODULE). The banner therefore:
//   1. materializes a minimal playwright-core layout in tmp, embedding the
//      REAL package.json + browsers.json captured at build time,
//   2. reassigns __dirname to <tmp>/lib so every computed path lands there,
//   3. wraps require: file-like ids go orig → createRequire → observable warn.
// String.raw keeps the regex escapes intact; ${…} still interpolates.
// playwright-core is a transitive dep — resolve it THROUGH playwright so the
// exact version playwright ships with is the one whose assets we embed.
const playwrightDir = dirname(require.resolve('playwright/package.json'));
const pwPkgPath = createRequire(join(playwrightDir, 'index.js')).resolve('playwright-core/package.json');
const pwRoot = dirname(pwPkgPath);
const pwPkgText = readFileSync(pwPkgPath, 'utf8');
const pwBrowsersText = readFileSync(join(pwRoot, 'browsers.json'), 'utf8');

const BANNER = String.raw`"use strict";
// Crash guard, registered before anything else can throw: a fatal error must
// print an observable message instead of a console window that flashes and
// disappears (double-click / Explorer launches). Pauses only on an interactive
// console; scripted runs (pipes, CI) exit immediately. FORGE_NO_PAUSE=1 opts out.
var __forge_fatal = function (code) {
  try {
    if (!process.env.FORGE_NO_PAUSE && process.stdin && process.stdin.isTTY && process.stdout && process.stdout.isTTY) {
      process.stdout.write("\nPress Enter to exit...");
      var __forge_rl = require("readline").createInterface({ input: process.stdin });
      __forge_rl.once("line", function () { process.exit(code); });
      return;
    }
  } catch (e) {}
  process.exit(code);
};
process.on("uncaughtException", function (e) {
  console.error("forge-bridge crashed (uncaught): " + ((e && e.stack) || e));
  __forge_fatal(1);
});
process.on("unhandledRejection", function (e) {
  console.error("forge-bridge crashed (unhandled rejection): " + ((e && e.stack) || e));
  __forge_fatal(1);
});
globalThis.__forgeCrashGuard = true;
// Diagnostic hook: FORGE_TEST_CRASH=1 exercises the guard end-to-end.
if (process.env.FORGE_TEST_CRASH) {
  setTimeout(function () { throw new Error("forge-bridge test crash (FORGE_TEST_CRASH=1)"); }, 10);
}
var __forge_orig_require = require;
var __forge_require_mod = require("module");
var __forge_require_path = require("path");
var __forge_require_os = require("os");
var __forge_require_fs = require("fs");
var __forge_assets = __forge_require_path.join(
  __forge_require_os.tmpdir(),
  "forge-bridge-pw-" + (typeof process.getuid === "function" ? process.getuid() : "x")
);
var __forge_pkg_text = ${JSON.stringify(pwPkgText)};
var __forge_browsers_text = ${JSON.stringify(pwBrowsersText)};
try {
  __forge_require_fs.mkdirSync(__forge_assets, { recursive: true });
  __forge_require_fs.mkdirSync(__forge_require_path.join(__forge_assets, "lib"), { recursive: true });
  var __forge_write_if_diff = function (file, text) {
    var current = null;
    try { current = __forge_require_fs.readFileSync(file, "utf8"); } catch (e) { current = null; }
    if (current !== text) __forge_require_fs.writeFileSync(file, text);
  };
  __forge_write_if_diff(__forge_require_path.join(__forge_assets, "package.json"), __forge_pkg_text);
  __forge_write_if_diff(__forge_require_path.join(__forge_assets, "browsers.json"), __forge_browsers_text);
} catch (e) {
  console.warn("forge-bridge: could not materialize playwright assets: " + e.message);
}
__dirname = __forge_require_path.join(__forge_assets, "lib");
require = function (id) {
  if (typeof id === "string" && (/^(?:[\\/]|[A-Za-z]:[\\/])/.test(id) || id.slice(-5) === ".json")) {
    try {
      return __forge_orig_require(id);
    } catch (e) {
      try {
        return __forge_require_mod.createRequire(__forge_require_path.join(__dirname, "entry.cjs"))(id);
      } catch (e2) {
        console.warn("forge-bridge: runtime file not available: " + id + " (" + (e2 && e2.code ? e2.code : e2.message) + ")");
        return {};
      }
    }
  }
  return __forge_orig_require(id);
};
`;

// ------------------------------------------------------------------ 1. bundle
mkdirSync(DIST, { recursive: true });
buildSync({
  entryPoints: [join(PKG_ROOT, 'src', 'cli.ts')],
  bundle: true,
  platform: 'node',
  format: 'cjs',
  target: 'node20',
  outfile: join(DIST, 'cli.cjs'),
  logLevel: 'warning',
  banner: { js: BANNER },
  // No minify: readable stack traces matter more than a few hundred KB inside
  // an executable that ships an entire Node runtime anyway.
});
const bundleBytes = statSync(join(DIST, 'cli.cjs')).size;
console.log(`bundle: dist/cli.cjs ${(bundleBytes / 1024).toFixed(0)} KB`);

// --------------------------------------------------------------- 2. sea blob
writeFileSync(
  SEA_CONFIG,
  JSON.stringify(
    {
      main: join(DIST, 'cli.cjs'),
      output: BLOB,
      disableExperimentalSEAWarning: true,
      useSnapshot: false,
      useCodeCache: false,
    },
    null,
    2,
  ),
  'utf8',
);
execFileSync(process.execPath, ['--experimental-sea-config', SEA_CONFIG], { stdio: 'inherit' });
console.log(`blob: dist/cli.blob ${(statSync(BLOB).size / 1024).toFixed(0)} KB`);

// ------------------------------------------------------------- 3. copy node
rmSync(OUT_PATH, { force: true });
copyFileSync(process.execPath, OUT_PATH);
if (!isWin) chmodSync(OUT_PATH, 0o755);

// ------------------------------------------------------------- 4. postject
function postjectArgs() {
  try {
    const pkgJson = require.resolve('postject/package.json');
    const bin = JSON.parse(readFileSync(pkgJson, 'utf8')).bin?.postject;
    if (bin) return [join(dirname(pkgJson), bin)];
  } catch {
    /* fall through to npx */
  }
  return null;
}

const localPostject = postjectArgs();
if (localPostject) {
  execFileSync(process.execPath, [localPostject, OUT_PATH, 'NODE_SEA_BLOB', BLOB, '--sentinel-fuse', FUSE], {
    stdio: 'inherit',
  });
} else {
  execFileSync('npx', ['--no-install', 'postject', OUT_PATH, 'NODE_SEA_BLOB', BLOB, '--sentinel-fuse', FUSE], {
    stdio: 'inherit',
    shell: isWin,
  });
}

// ------------------------------------------------------------------ done
const mb = (statSync(OUT_PATH).size / (1024 * 1024)).toFixed(1);
console.log(`build-sea: OK → ${OUT_PATH} (${mb} MB)`);
if (!existsSync(OUT_PATH)) process.exit(1);
