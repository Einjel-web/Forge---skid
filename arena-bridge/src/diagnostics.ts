/**
 * Diagnostics dumps (§9): any selector/battle/stall failure writes
 * `.diagnostics/<ts>/` with a screenshot, the HTML snapshot, the selector that
 * failed, and the fingerprint diff. Recovery from a LMArena UI change starts here:
 * read the dump → fix selectors.ts → npm run verify → refresh the baseline.
 *
 * Dumping must never throw — a failure to dump is printed, not propagated.
 */

import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import type { Page } from 'playwright';

export type DumpManifest = {
  ts: string;
  reason: string;
  selector?: string;
  url?: string;
  fingerprintDiff?: string[];
  extra?: Record<string, unknown>;
};

export type DumpResult = {
  dir: string;
  manifest: DumpManifest;
  files: string[];
  /** Null when even the directory could not be created (printed, never thrown). */
  ok: boolean;
};

/** `.diagnostics/<iso-ts-safe>/` under `root` (repo root by default). */
export function createDumpDir(root: string, ts = new Date().toISOString()): string {
  const safe = ts.replace(/[:.]/g, '-');
  const dir = join(root, '.diagnostics', safe);
  mkdirSync(dir, { recursive: true });
  return dir;
}

function slug(reason: string): string {
  return reason
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, '-')
    .replace(/^-+|-+$/g, '')
    .slice(0, 48) || 'failure';
}

/**
 * Best-effort dump. Returns the directory on success; `ok:false` when the dump
 * itself failed (caller prints the reason — §0.8, nothing silent).
 */
export async function dumpOnFailure(opts: {
  root: string;
  reason: string;
  page?: Page;
  selector?: string;
  fingerprintDiff?: string[];
  extra?: Record<string, unknown>;
}): Promise<DumpResult> {
  const ts = new Date().toISOString();
  const manifest: DumpManifest = {
    ts,
    reason: opts.reason,
    selector: opts.selector,
    url: opts.page ? safeUrl(opts.page.url()) : undefined,
    fingerprintDiff: opts.fingerprintDiff,
    extra: opts.extra,
  };
  const files: string[] = [];
  try {
    const dir = createDumpDir(opts.root, ts);
    const base = `${slug(opts.reason)}`;

    writeFileSync(join(dir, 'manifest.json'), JSON.stringify(manifest, null, 2) + '\n', 'utf8');
    files.push('manifest.json');

    if (opts.page && !opts.page.isClosed()) {
      try {
        const html = await opts.page.content();
        writeFileSync(join(dir, `${base}.html`), html, 'utf8');
        files.push(`${base}.html`);
      } catch (e) {
        console.warn(`diagnostics: html snapshot failed: ${msg(e)}`);
      }
      try {
        const shot = await opts.page.screenshot({ fullPage: false });
        writeFileSync(join(dir, `${base}.png`), shot);
        files.push(`${base}.png`);
      } catch (e) {
        console.warn(`diagnostics: screenshot failed: ${msg(e)}`);
      }
    }

    return { dir, manifest, files, ok: true };
  } catch (e) {
    console.warn(`diagnostics: dump failed entirely: ${msg(e)}`);
    return { dir: '(none)', manifest, files, ok: false };
  }
}

function safeUrl(u: string): string {
  // Strip query/fragment — they can carry session material.
  try {
    const parsed = new URL(u);
    return parsed.origin + parsed.pathname;
  } catch {
    return u;
  }
}

function msg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
