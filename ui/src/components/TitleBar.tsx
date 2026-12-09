import { useEffect, useState } from 'react';
import { api, shell } from '../lib/api';
import { useApp } from '../lib/store';

/** Live runtime process indicator — visible proof the hands (:20141) are alive. */
function RuntimeChip() {
  const [s, setS] = useState<{ health_ok?: boolean | null; spawned?: boolean; pid?: number | null; error?: string | null; log_path?: string | null } | null>(null);
  useEffect(() => {
    let alive = true;
    const tick = () =>
      void api.runtimeStatus().then((r) => { if (alive) setS(r); }).catch(() => { if (alive) setS({ spawned: false, error: 'unreachable' }); });
    tick();
    const id = setInterval(tick, 5000);
    return () => { alive = false; clearInterval(id); };
  }, []);
  const tone = !s ? 'bg-zinc-800 text-zinc-500'
    : s.health_ok ? 'bg-emerald-500/10 text-emerald-400'
    : s.spawned ? 'bg-amber-500/10 text-amber-400'
    : 'bg-red-500/15 text-red-400';
  const label = !s ? 'runtime …'
    : s.health_ok ? `runtime ok${s.pid ? ` · ${s.pid}` : ''}`
    : s.spawned ? 'runtime starting…'
    : `runtime ${s.error ?? 'down'}`;
  return (
    <span
      className={`rounded px-1.5 py-0.5 ${tone}`}
      title={`Runtime process status (updates every 5s). Log: ${s?.log_path ?? '—'} · click-free indicator — full detail in Settings`}
    >
      {label}
    </span>
  );
}

/** Frameless title bar (§7.1): drag region + window controls via Tauri. */
export default function TitleBar() {
  const health = useApp((s) => s.health);
  const setModal = useApp((s) => s.setModal);

  const ctrl = (cmd: string) => () => void shell.invoke(cmd);

  return (
    <div className="flex h-9 shrink-0 items-center justify-between border-b border-zinc-800/80 bg-zinc-950/90 pl-3 select-none">
      <div className="flex items-center gap-3 text-[11px] text-zinc-500">
        <span className="font-semibold tracking-wide text-zinc-300">FORGE</span>
        <span className="hidden sm:inline">coding agent · acts on this machine</span>
        <RuntimeChip />
        {health &&
          (health.providers.length === 0 ? (
            <button
              className="rounded bg-amber-500/15 px-1.5 py-0.5 text-amber-400 hover:bg-amber-500/25"
              onClick={() => setModal('settings', true)}
              title="No model provider is configured — click to add one"
            >
              set up a model
            </button>
          ) : (
            <span
              className="rounded bg-emerald-500/10 px-1.5 py-0.5 text-emerald-400"
              title={`Fallback order: ${health.providers.join(' → ')}`}
            >
              {health.last_provider || health.providers.join(' → ')}
            </span>
          ))}
      </div>

      <div className="flex h-full items-stretch">
        <button
          className="px-3 text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200"
          onClick={() => setModal('palette', true)}
          title="Command palette (Ctrl+K)"
        >
          ⌘K
        </button>
        {shell.isTauri() && (
          <>
            <button className="px-3 text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200" onClick={ctrl('win_minimize')} aria-label="Minimize">
              ─
            </button>
            <button className="px-3 text-zinc-500 hover:bg-zinc-800 hover:text-zinc-200" onClick={ctrl('win_toggle_maximize')} aria-label="Maximize">
              □
            </button>
            <button className="px-3 text-zinc-500 hover:bg-red-500/80 hover:text-white" onClick={ctrl('win_close')} aria-label="Close">
              ✕
            </button>
          </>
        )}
      </div>
    </div>
  );
}
