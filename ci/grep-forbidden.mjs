#!/usr/bin/env node
// §11 forbidden-strings gate — the build fails on any hit.
// The enforcement list lives in this file; this file is the only path excluded
// from its own scan (it must contain the strings it forbids).

import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { fileURLToPath } from 'node:url';

const ROOT = join(fileURLToPath(new URL('.', import.meta.url)), '..');
const SELF = relative(ROOT, fileURLToPath(import.meta.url));

// §11 literal list. Matching is case-insensitive.
const FORBIDDEN = [
  'claude-5',
  'opus-5',
  'sonnet-5',
  'haiku-5',
  'fable',
  'gpt-6',
  'gpt-7',
  'gemini-4',
  'gemini-5',
  'deepseek-v4',
  'deepseek-v5',
  'qwen4',
  'qwen5',
  'grok-4.5',
  'grok-5',
  'per million tokens',
  '$/Mtok',
  'cost_usd',
  'spend_usd',
  'budget_usd',
  'cost tag',
  'metered path',
  'free forever',
  'listed at $0',
  'api.anthropic.com',
  'api.openai.com',
  'ANTHROPIC_API_KEY',
  'AutomationControlled',
  'playwright-stealth',
  'navigator.webdriver',
];

// §0.3 — any "$" followed by a number, in any denomination.
const CURRENCY = /\$\s*\d/;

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
    if (CURRENCY.test(line)) {
      hits.push({ file: rel, line: i + 1, token: '$<number>', text: line.trim().slice(0, 160) });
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
  console.error(`FORBIDDEN STRINGS: ${hits.length} hit(s) — build fails (§11)\n`);
  for (const h of hits) {
    console.error(`  ${h.file}:${h.line}  [${h.token}]`);
    console.error(`    ${h.text}`);
  }
  process.exit(1);
}

console.log('grep-forbidden: clean — 0 hits across the repository (§11).');
