# FORGE

**LMArena decides, FORGE writes.**

FORGE turns *"fix this bug"* into *"bug is fixed and tests pass"* by operating your actual
filesystem and shell, with the model as a planner reached exclusively through a local
Playwright bridge into lmarena.ai.

---

## Read this first — risk disclosure

This text is also a blocking first-run screen in the UI (§7.4). Read it once here:

- **LMArena is a third-party service.** FORGE drives it through a local browser bridge
  that you run on your machine. Automating it may violate LMArena's terms of service and
  can get your account terminated. You accept that risk; FORGE discloses it rather than
  engineering around it.
- **Files shown to the model leave your machine.** Everything you open in a workspace is
  sent as text to LMArena. Do not open material you are not willing to send.
- **FORGE does not evade detection.** There is no stealth plugin, no webdriver flag
  override, no fingerprint mutation, and no CAPTCHA solving anywhere in this codebase.
  The CI grep (`ci/grep-forbidden.mjs`) enforces that on every build.
- **Outside our control:** LMArena UI changes, LMArena outages, and account risk. When
  they happen FORGE *pauses* with an observable reason and a resume path — it never
  corrupts state, never silently falls back, and there is no second provider.

The design rule behind everything here: **nothing is silent, nothing is lost, nothing
requires a reinstall.** Every failure produces an observable state and a recovery path.

---

## Status

**v1.0.5 — the full desktop app; QA-correct bridge health end to end**
(the runtime's HTTP client now decodes chunked responses — the exact defect
that made a healthy bridge look dead — plus streaming SSE decoding, tests
that lock both, red-state self-heal, and a release gate that requires the
runtime's own Rust client to see the installed bridge healthy).

| Milestone | State |
|---|---|
| M0 — browser, selectors, verify, fingerprint baseline | built — gate is `npm run verify` (runs on your machine) |
| M1 — chat driver, server, SSE endpoints | built — `forge-bridge serve` |
| M2 — prompt protocol, reply grammar, repair budget | built — parser owns prompt+parse together |
| M3/M4 — engine, 14 tools, permissions, sessions, doctor | built — `runtime/` crate, cargo tests green |
| M5 — Agent Mode | honest gate: refuses with the exact error until probed |
| M6 — React UI + Tauri shell | built — one bundle for Tauri and browser |
| M7 — hardening | CI: forbidden-strings grep, selftests, bundle budget, cargo check/test on Linux + Windows |

`BENCHMARK.md` is written by the verify gate with measured values only — it does not
exist until the first green run on your machine.

## Releases — one installer, everything inside (v1.0.1+)

Every `v*` tag builds the **whole app** on CI (gates → bridge SEA → runtime
release build → Tauri NSIS → smoke of `/health` + `/ui` + doctor → package):

- **Download:** https://github.com/Einjel-web/Forge---skid/releases/tag/v1.0.5
- `FORGE-Setup-v1.0.5.exe` — **the only thing to download**: runtime, bridge,
  and UI are all inside; it installs one app (no extra exes to figure out)
- `SHA256SUMS.txt` — verify what you downloaded

Launch behavior: the runtime binds its port first; the bridge's chunked
responses are decoded correctly by the runtime's own client (verified by a
release gate against the installed files); the engine waits up to 60s for
the bridge and pauses with the guardian's reason **plus the `bridge.log`
tail** if it never comes up; bridge-down pauses **auto-resume** when the
bridge is healthy again; red bridge state self-heals with periodic probe
respawns. Diagnostics are on-screen — a black, silent, or unexplained
window is not possible.

First run of the app: log into LMArena in the Chrome window FORGE opens →
Settings → **Calibrate selectors** → New task. `forge doctor` (or Settings →
Run doctor) reports every subsystem. The build is reproducible from the tag —
workflow is `.github/workflows/release.yml`.

## Quickstart (M0, from source)

Prerequisites:

- Node 20+ and **Google Chrome** installed (the bridge drives your real Chrome, `channel:'chrome'`)
- **pnpm** (`npm install -g pnpm`, or `corepack enable`)
- an LMArena account you can log into in the Chrome window FORGE opens

```bash
pnpm install               # workspace install (arena-bridge)
npm run verify             # M0 gate — opens Chrome against lmarena.ai
npm run inspect            # helper: dump candidate selectors from the live DOM
npm run inspect -- --fill  # apply high-confidence suggestions into src/selectors.ts
npm test                   # pure-logic self-tests (no browser needed)
npm run lint:forbidden     # §11 CI grep
npm run ci                 # forbidden strings + typecheck + tests + bundle gate
```

### The M0 loop

`src/selectors.ts` ships with `TODO(M0):…` placeholders. The gate is red until every
field is filled from the live DOM:

1. `npm run verify` — launches Chrome with your real profile, proves login survives a
   fresh open, then reports which selectors are still placeholders (with suggestions).
2. `npm run inspect` — prints a candidate table per field, matched against the real page.
3. `npm run inspect -- --fill` — writes the high-confidence, exactly-one matches into
   `src/selectors.ts`. Fields with no match on the page are recorded as `null`
   (*verified absent* — an answer, not an omission).
4. Re-run `npm run verify` until green. Green writes `BENCHMARK.md` (Agent Mode yes/no,
   input limit, parse-relevant facts) and the fingerprint baseline.

Notes:

- The Chrome window FORGE opens uses your **real Chrome profile** so the LMArena session
  survives restarts. Close your own Chrome before running verify — a profile cannot be
  open in two browsers at once. If you prefer a dedicated profile, set
  `FORGE_BRIDGE_PROFILE=/path/to/dir` (you will log in once there; persistence is then
  proven against that directory).
- If Chrome is not installed, or the profile is locked, verify fails with the exact
  reason and the recovery step — never a stack trace into the void.
- M0 sends **zero** messages to LMArena. Nothing is typed-and-sent; the input-limit
  measurement is client-side only.

## Repository layout

```
forge/
├─ README.md               this file — risk disclosure first (§12.12)
├─ pnpm-workspace.yaml
├─ ci/
│  ├─ grep-forbidden.mjs   §11 — build fails on any hit
│  └─ bundle-size.mjs      §8 — initial JS ≤ 250 KB gzip
├─ arena-bridge/           Node · hono · playwright · zod (3 deps, no more)
│  ├─ src/browser.ts       persistent Chrome, forceChatMode, probes
│  ├─ src/selectors.ts     SEL.* + candidate table (M0 fills from live DOM)
│  ├─ src/fingerprint.ts   structural DOM hash, drift diff
│  ├─ src/diagnostics.ts   .diagnostics/<ts>/ dumps on any selector failure
│  └─ scripts/verify.ts    M0 gate · scripts/inspect.ts fill helper
├─ runtime/                Rust (axum) — joins at M3
├─ ui/                     React 19 bundle — joins at M6
├─ src-tauri/              Tauri 2 shell — joins at M6
└─ cli/                    forge CLI — joins at M4
```

## Constraints enforced on every build

- **No currency, no prices, no rates, anywhere.** `/cost` (later milestone) reports token
  counts and throttle headroom only.
- **§11 forbidden strings** — model names of things that do not exist, currency markers,
  provider API hosts and keys, automation-evasion markers. Any hit fails the build.
- **No silent fallback.** The only provider is `arena` via the bridge.
- **Transactional writes** (M3+): a write is intended-content-verified or pre-call-exact.
  No third state.
- **Budgets are merge gates** (§8): 250 KB gz initial JS, frame budgets, ≤3 visible
  blurs, memory ceilings. A feature that breaks a budget is cut — not the budget.

## Standard maintenance

When LMArena ships a UI change (expect every few weeks), a selector will stop matching.
FORGE reacts with a dump, not a mystery: `.diagnostics/<timestamp>/` gets a screenshot,
the HTML snapshot, the selector that failed, and the fingerprint diff. Recovery is
read the dump → fix `src/selectors.ts` → `npm run verify` → refresh the baseline.
That is routine maintenance, recorded here so it is never a surprise.
