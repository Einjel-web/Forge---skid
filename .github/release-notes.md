# FORGE v1.0.2 — the black window, root-caused and gated shut

**v1.0.1 still opened a black, silent window. This release names the exact defect, fixes it on both sides, and adds an installation-level gate that reproduces your screen on CI — so this class of failure cannot ship again.**

## What actually happened (root cause, proven in code)

The UI bundle is built with **relative** asset URLs (`base: './'`), and the window opened `http://127.0.0.1:20141/ui` **without a trailing slash**. Per URL-resolution rules, `./assets/index-*.js` then resolves to the **server root** (`/assets/…`), not `/ui/assets/…`. The runtime's SPA fallback answered those requests with `index.html` (`text/html`), and browsers **refuse to execute module scripts with the wrong MIME type** — so:

- the HTML painted (dark canvas via `<meta color-scheme dark>`) → **black window**,
- React never mounted → **no UI, no error, no log line** — silence.

## The fix (all layers)

| Layer | Change |
|---|---|
| Window | opens `http://127.0.0.1:20141/ui/` (correct base) and **re-navigates after `/health` passes** |
| Runtime | `/ui` now **308-redirects to `/ui/`**; the SPA fallback **404s asset paths** — HTML is never served as JavaScript again |
| UI | inline **watchdog script** in `index.html`: any load failure, JS crash, or "React didn't mount in 5s" paints a red on-page diagnostic with the log path — a black window is now impossible |
| App shell | layout-proof **BFS discovery** of `forge-runtime.exe` and the UI bundle (works in any install layout); the startup error page is also **injected via `eval`** if the data-URL navigation is refused |
| Cosmetic | window background pinned to the app color — no white/black flash frames |

## The new gate: your exact scenario, on every release

The release pipeline now **silently installs the real setup exe** on the Windows runner and runs every check **against the installed files**:

1. install root contains **exactly one app exe** (the "why so many exe" rule, enforced);
2. installed bridge exe runs (static-CRT proof);
3. installed runtime answers `/health` + `/doctor`;
4. `GET /ui/` HTML, **every referenced asset** fetched with correct `Content-Type`;
5. `/ui` redirects (308); root-level asset paths **404 instead of returning HTML**;
6. **headless Edge renders the live app** and the DOM must contain the landing screen (`Start a task`) with the watchdog silent — i.e., React actually mounted, exactly what failed on your machine.

Any red → no release.

## If anything ever goes wrong again

The window shows a red diagnostic (never black): the reason, the failing URL, and `runtime.log` at `%LOCALAPPDATA%\.forge\runtime.log`. Send both.

## Upgrade

Download `FORGE-Setup-v1.0.2.exe` (the only file you need), install, launch.

### SHA-256

See `SHA256SUMS.txt` on this release. PowerShell: `Get-FileHash <file> -Algorithm SHA256`.
