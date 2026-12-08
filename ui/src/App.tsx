import { useEffect, useState } from 'react';

type Health = {
  status: string;
  version: string;
  sessions: number;
  bridge: { url: string; healthy: boolean; red: boolean; reason: string };
  workspace: string;
};

/**
 * Scaffold shell — replaced by the full §7 layout (title bar, transcript,
 * command bar, settings, diagnostics). Kept functional: it reads /health so
 * the first build already proves the runtime wiring end to end.
 */
export default function App() {
  const [health, setHealth] = useState<Health | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let alive = true;
    const tick = async () => {
      try {
        const r = await fetch('/health');
        if (!r.ok) throw new Error(`HTTP ${r.status}`);
        const v = (await r.json()) as Health;
        if (alive) {
          setHealth(v);
          setError(null);
        }
      } catch (e) {
        if (alive) setError(e instanceof Error ? e.message : String(e));
      }
    };
    tick();
    const id = window.setInterval(tick, 5000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, []);

  return (
    <div className="flex h-screen w-screen flex-col items-center justify-center gap-4 bg-zinc-950 text-zinc-200">
      <h1 className="text-3xl font-semibold tracking-tight">FORGE</h1>
      <p className="text-sm text-zinc-500">local planner · your machine · your session</p>
      {error && <p className="text-sm text-red-400">runtime unreachable: {error}</p>}
      {health && (
        <div className="rounded-lg border border-zinc-800 bg-zinc-900 p-4 font-mono text-xs">
          <div>
            runtime <span className="text-emerald-400">{health.status}</span> v{health.version}
          </div>
          <div>
            bridge{' '}
            <span className={health.bridge.healthy ? 'text-emerald-400' : 'text-amber-400'}>
              {health.bridge.healthy ? 'healthy' : 'waiting'}
            </span>{' '}
            {health.bridge.url}
          </div>
          <div>sessions: {health.sessions}</div>
          <div className="text-zinc-500">{health.workspace}</div>
        </div>
      )}
    </div>
  );
}
