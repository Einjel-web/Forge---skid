#!/usr/bin/env node
// Forbidden-strings gate — the build fails on any hit.
// The enforcement list lives in this file; this file is the only path excluded
// from its own scan (it must contain the strings it forbids).

import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(fileURLToPath(new URL('.', import.meta.url)), '..');
const SELF = relative(ROOT, fileURLToPath(import.meta.url));

// Literal list (case-insensitive). FORGE must never contain browser-automation
// evasion code or a scraping path into a chat website: models are reached only
// through official APIs. Secrets must never be committed.
const FORBIDDEN = [
  'playwright',
  'puppeteer',
  'lmarena.ai',
  'AutomationControlled',
  'playwright-stealth',
  'puppeteer-extra',
  'navigator.webdriver',
  'undetected-chromedriver',
  'captcha solver',
];

// Committed API keys (Google "AIza…", OpenRouter "sk-or-…", generic "sk-…").
const SECRET = /\b(AIza[0-9A-Za-z_-]{30,}|sk-or-v1-[0-9a-f]{20,}|sk-[A-Za-z0-9]{32,})\b/;

const EXCLUDE_DIRS = new Set([
  '.git',
  'node_modules',
  'dist',
  'build',
  'out',
  'coverage',
  '.diagnostics',
  '.forge-checkpoints',
  '.forge',
  '.turbo',
  '.next',
  '.pnpm-store',
  'target',
]);

const SKIP_EXT = new Set([
  '.png', '.jpg', '.jpeg', '.gif', '.webp', '.ico', '.pdf',
  '.zip', '.gz', '.br', '.woff', '.woff2', '.ttf', '.otf',
  '.mp4', '.webm', '.wasm', '.sqlite', '.db',
]);

const hits = [];

function scanFile(absPath) {
  const rel = relative(ROOT, absPath);
  if (rel === SELF) return;
  const ext = rel.slice(rel.lastIndexOf('.')).toLowerCase();
  if (SKIP_EXT.has(ext)) return;
  let buf;
  try {
    buf = readFileSync(absPath);
  } catch {
    return; // unreadable file: observable? no — unreadable files are not content. Skip.
  }
  if (buf.includes(0)) return; // binary
  const text = buf.toString('utf8');
  const lines = text.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    const lower = line.toLowerCase();
    for (const f of FORBIDDEN) {
      if (lower.includes(f.toLowerCase())) {
        hits.push({ file: rel, line: i + 1, token: f, text: line.trim().slice(0, 160) });
      }
    }
    if (SECRET.test(line)) {
      hits.push({ file: rel, line: i + 1, token: 'api-key', text: '(line hidden — looks like a committed API key)' });
    }
  }
}

function walk(dir) {
  let entries;
  try {
    entries = readdirSync(dir, { withFileTypes: true });
  } catch {
    return;
  }
  for (const e of entries) {
    if (e.name.startsWith('.') && e.isDirectory() && EXCLUDE_DIRS.has(e.name)) continue;
    if (e.isDirectory()) {
      if (EXCLUDE_DIRS.has(e.name)) continue;
      walk(join(dir, e.name));
    } else if (e.isFile()) {
      scanFile(join(dir, e.name));
    }
  }
}

walk(ROOT);

if (hits.length > 0) {
  console.error(`FORBIDDEN STRINGS: ${hits.length} hit(s) — build fails\n`);
  for (const h of hits) {
    console.error(`  ${h.file}:${h.line}  [${h.token}]`);
    console.error(`    ${h.text}`);
  }
  process.exit(1);
}

console.log('grep-forbidden: clean — 0 hits across the repository.');
