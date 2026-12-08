import { shell } from '../lib/api';
import { useApp } from '../lib/store';

/** Frameless title bar (§7.1): drag region + window controls via Tauri. */
export default function TitleBar() {
  const health = useApp((s) => s.health);
  const setModal = useApp((s) => s.setModal);
  const bridge = health?.bridge;

  const ctrl = (cmd: string) => () => void shell.invoke(cmd);

  return (
    <div className="flex h-9 shrink-0 items-center justify-between border-b border-zinc-800/80 bg-zinc-950/90 pl-3 select-none">
      <div className="flex items-center gap-3 text-[11px] text-zinc-500">
        <span className="font-semibold tracking-wide text-zinc-300">FORGE</span>
        <span className="hidden sm:inline">plans in your LMArena account · acts on this machine</span>
        {bridge && (
          <span
            className={`rounded px-1.5 py-0.5 ${
              bridge.red
                ? 'bg-red-500/15 text-red-400'
                : bridge.healthy
                  ? 'bg-emerald-500/10 text-emerald-400'
                  : 'bg-amber-500/10 text-amber-400'
            }`}
            title={bridge.reason}
          >
            bridge {bridge.red ? 'red' : bridge.healthy ? 'ok' : 'starting'}
          </span>
        )}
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
