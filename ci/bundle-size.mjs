#!/usr/bin/env node
// §8 budget gate — initial JS ≤ 250 KB gzip. The build fails over the limit.

import { existsSync, readFileSync, readdirSync } from 'node:fs';
import { gzipSync } from 'node:zlib';
import { join, resolve, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(fileURLToPath(new URL('.', import.meta.url)), '..');
const UI = join(ROOT, 'ui');
const DIST = join(UI, 'dist');
const LIMIT_BYTES = 250 * 1024; // §8.2 initial JS ≤ 250 KB gzip

if (!existsSync(UI)) {
  console.log('bundle-size: ui/ not scaffolded yet — gate inactive until the UI milestone lands. (explicit skip, nothing measured)');
  process.exit(0);
}
if (!existsSync(DIST)) {
  console.error('bundle-size: ui/ exists but ui/dist is missing — run the UI build first. FAIL');
  process.exit(1);
}

const indexHtml = join(DIST, 'index.html');
if (!existsSync(indexHtml)) {
  console.error('bundle-size: ui/dist/index.html missing — build produced no entry. FAIL');
  process.exit(1);
}

const html = readFileSync(indexHtml, 'utf8');

// Initial graph = <script src> + <link rel="modulepreload"> / <link rel="preload" as="script">.
const initial = new Set();
for (const m of html.matchAll(/<script[^>]+src="([^"]+)"/g)) initial.add(m[1]);
for (const m of html.matchAll(/<link[^>]+rel="(modulepreload|preload)"[^>]+href="([^"]+)"/g)) {
  const href = m[2];
  const asScript = m[0].includes('as="script"') || m[1] === 'modulepreload';
  if (asScript) initial.add(href);
}

if (initial.size === 0) {
  console.error('bundle-size: no script references found in index.html — cannot measure. FAIL');
  process.exit(1);
}

const rows = [];
let total = 0;
for (const ref of [...initial].sort()) {
  const abs = resolve(DIST, ref.replace(/^\//, ''));
  if (!abs.startsWith(DIST)) {
    console.error(`bundle-size: script ref escapes dist: ${ref}. FAIL`);
    process.exit(1);
  }
  if (!existsSync(abs)) {
    console.error(`bundle-size: referenced asset missing: ${relative(ROOT, abs)}. FAIL`);
    process.exit(1);
  }
  const gz = gzipSync(readFileSync(abs)).length;
  rows.push({ ref, gz });
  total += gz;
}

const kb = (n) => (n / 1024).toFixed(1) + ' KB';
console.log('bundle-size: initial JS (gzip)');
for (const r of rows) console.log(`  ${kb(r.gz).padStart(10)}  ${r.ref}`);
console.log(`  ${kb(total).padStart(10)}  TOTAL  (limit ${kb(LIMIT_BYTES)})`);

// Informational: everything else in dist (lazy chunks are allowed to exist; only initial counts).
try {
  let rest = 0;
  const walk = (d) => {
    for (const e of readdirSync(d, { withFileTypes: true })) {
      const p = join(d, e.name);
      if (e.isDirectory()) walk(p);
      else if (e.name.endsWith('.js')) {
        const rel = './' + relative(DIST, p).replace(/\\/g, '/');
        const isInitial = [...initial].some((i) => i === rel || i === '/' + relative(DIST, p).replace(/\\/g, '/'));
        if (!isInitial) rest += gzipSync(readFileSync(p)).length;
      }
    }
  };
  walk(DIST);
  console.log(`  ${kb(rest).padStart(10)}  lazy chunks (not gated)`);
} catch {
  /* informational only */
}

if (total > LIMIT_BYTES) {
  console.error(`bundle-size: FAIL — initial JS ${kb(total)} exceeds ${kb(LIMIT_BYTES)}. Cut the feature, not the budget (§8.2).`);
  process.exit(1);
}
console.log('bundle-size: PASS');
