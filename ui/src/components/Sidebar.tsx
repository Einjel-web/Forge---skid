import { useEffect, useState } from 'react';
import { useApp } from '../lib/store';
import type { Status } from '../lib/api';

function chip(status: Status): { text: string; cls: string } {
  switch (status.state) {
    case 'running':
      return { text: 'running', cls: 'bg-amber-500/15 text-amber-400' };
    case 'waiting_permission':
      return { text: 'approve?', cls: 'bg-sky-500/15 text-sky-400' };
    case 'paused':
      return { text: 'paused', cls: 'bg-zinc-700/60 text-zinc-300' };
    case 'done':
      return { text: 'done', cls: 'bg-emerald-500/10 text-emerald-400' };
    case 'failed':
      return { text: 'failed', cls: 'bg-red-500/15 text-red-400' };
  }
}

export default function Sidebar({ onNew }: { onNew: () => void }) {
  const sessions = useApp((s) => s.sessions);
  const activeId = useApp((s) => s.activeId);
  const select = useApp((s) => s.select);
  const setModal = useApp((s) => s.setModal);
  const [filter, setFilter] = useState('');

  useEffect(() => {
    void useApp.getState().refreshSessions();
    const id = window.setInterval(() => void useApp.getState().refreshSessions(), 5000);
    return () => window.clearInterval(id);
  }, []);

  const shown = sessions.filter(
    (s) =>
      s.title.toLowerCase().includes(filter.toLowerCase()) ||
      s.id.includes(filter),
  );

  return (
    <aside className="flex w-60 shrink-0 flex-col border-r border-zinc-800/80 bg-zinc-950">
      <div className="flex gap-2 p-2">
        <button
          onClick={onNew}
          className="flex-1 rounded-md bg-amber-500/90 px-3 py-1.5 text-sm font-medium text-zinc-950 hover:bg-amber-400"
        >
          + New task
        </button>
      </div>
      <div className="px-2 pb-2">
        <input
          value={filter}
          onChange={(e) => setFilter(e.target.value)}
          placeholder="filter sessions"
          className="w-full rounded border border-zinc-800 bg-zinc-900/60 px-2 py-1 text-xs text-zinc-300 outline-none placeholder:text-zinc-600 focus:border-zinc-600"
        />
      </div>

      <nav className="flex-1 overflow-y-auto px-1.5 pb-2 text-sm">
        {shown.length === 0 && (
          <p className="px-2 py-4 text-xs text-zinc-600">No sessions yet — start a task.</p>
        )}
        {shown.map((s) => {
          const c = chip(s.status);
          return (
            <button
              key={s.id}
              onClick={() => void select(s.id)}
              className={`mb-1 flex w-full flex-col items-start gap-1 rounded-md px-2 py-1.5 text-left ${
                activeId === s.id ? 'bg-zinc-900 ring-1 ring-zinc-800' : 'hover:bg-zinc-900/60'
              }`}
            >
              <span className="line-clamp-2 w-full text-[13px] text-zinc-200">{s.title}</span>
              <span className="flex w-full items-center justify-between text-[10px] text-zinc-500">
                <span className={`rounded px-1 ${c.cls}`}>{c.text}</span>
                <span>{new Date(s.updated * 1000).toLocaleTimeString()}</span>
              </span>
              {s.parent && <span className="text-[10px] text-zinc-600">subagent of {s.parent.slice(0, 12)}…</span>}
            </button>
          );
        })}
      </nav>

      <div className="border-t border-zinc-800/80 p-2 text-xs">
        <button
          onClick={() => setModal('settings', true)}
          className="w-full rounded px-2 py-1.5 text-left text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200"
        >
          ⚙ Settings
        </button>
        <button
          onClick={() => setModal('diag', true)}
          className="w-full rounded px-2 py-1.5 text-left text-zinc-400 hover:bg-zinc-900 hover:text-zinc-200"
        >
          ▤ Diagnostics
        </button>
      </div>
    </aside>
  );
}
