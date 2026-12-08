/**
 * Runtime path resolution that works in BOTH contexts:
 *  - repo mode: `tsx scripts/…` from a FORGE checkout (workspace marker found)
 *  - packaged mode: the single-file exe, possibly run from any directory
 *
 * No import.meta anywhere — the SEA bundle is CommonJS, and import.meta is
 * empty there (it would crash at module load).
 */

import { existsSync } from 'node:fs';
import { dirname, join } from 'node:path';

/** Repo root: FORGE_ROOT env wins, then walk up for a workspace/git marker, else cwd. */
export function forgeRoot(): string {
  const env = process.env.FORGE_ROOT?.trim();
  if (env) return env;
  let dir = process.cwd();
  for (let i = 0; i < 8; i++) {
    if (existsSync(join(dir, 'pnpm-workspace.yaml')) || existsSync(join(dir, '.git'))) return dir;
    const up = dirname(dir);
    if (up === dir) break;
    dir = up;
  }
  return process.cwd();
}

export function isCheckout(root = forgeRoot()): boolean {
  return existsSync(join(root, 'pnpm-workspace.yaml'));
}

/**
 * Where src/selectors.ts lives. null when running the packaged exe outside a
 * checkout (the bundled snapshot in selectors.ts is used instead).
 */
export function selectorsPath(): string | null {
  const env = process.env.FORGE_SELECTORS_PATH?.trim();
  if (env) return env;
  const root = forgeRoot();
  const candidates = [join(root, 'arena-bridge', 'src', 'selectors.ts'), join(root, 'src', 'selectors.ts')];
  for (const c of candidates) if (existsSync(c)) return c;
  return null;
}

/** Fingerprint baseline: inside a checkout → arena-bridge/baseline; else .forge/ under root. */
export function baselinePath(): string {
  const root = forgeRoot();
  if (isCheckout(root)) return join(root, 'arena-bridge', 'baseline', 'fingerprint.json');
  return join(root, '.forge', 'fingerprint-baseline.json');
}

/** BENCHMARK.md only exists as a concept inside a checkout; null otherwise. */
export function benchmarkPath(): string | null {
  const root = forgeRoot();
  return isCheckout(root) ? join(root, 'BENCHMARK.md') : null;
}

/** Diagnostics dumps land under the root (`.diagnostics/<ts>/`, §9). */
export function diagnosticsRoot(): string {
  return forgeRoot();
}
