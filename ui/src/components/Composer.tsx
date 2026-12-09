import { useRef, useState } from 'react';
import { useApp } from '../lib/store';

const MODES = ['default', 'acceptEdits', 'plan', 'bypassPermissions'] as const;

/** Composer (§7.4): Enter sends, Esc pauses, mode selector, honest hints. */
export default function Composer({ onNewTask }: { onNewTask: () => void }) {
  const [text, setText] = useState('');
  const activeId = useApp((s) => s.activeId);
  const session = useApp((s) => s.session);
  const send = useApp((s) => s.send);
  const pause = useApp((s) => s.pause);
  const resume = useApp((s) => s.resume);
  const toastMsg = useApp((s) => s.toastMsg);
  const taRef = useRef<HTMLTextAreaElement>(null);

  const status = session?.status.state ?? 'idle';
  const busy = status === 'running' || status === 'waiting_permission';
  const canSend = Boolean(activeId) && !busy && text.trim().length > 0;

  const doSend = async () => {
    if (!canSend) return;
    const t = text;
    setText('');
    try {
      await send(t);
    } catch (e) {
      toastMsg(e instanceof Error ? e.message : String(e));
      setText(t);
    }
  };

  return (
    <div className="border-t border-zinc-800/80 bg-zinc-950 p-3">
      {!activeId && (
        <button
          onClick={onNewTask}
          className="mb-2 w-full rounded-lg border border-dashed border-zinc-700 px-4 py-3 text-sm text-zinc-500 hover:border-amber-500/50 hover:text-amber-400"
        >
          Start your first task — FORGE works in your workspace, on this machine.
        </button>
      )}
      <div className="flex items-end gap-2 rounded-xl border border-zinc-800 bg-zinc-900/70 p-2 focus-within:border-zinc-600">
        <textarea
          ref={taRef}
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === 'Enter' && !e.shiftKey) {
              e.preventDefault();
              void doSend();
            }
          }}
          disabled={!activeId}
          rows={Math.min(8, Math.max(2, text.split('\n').length))}
          placeholder={
            activeId
              ? busy
                ? 'Working — Esc pauses, nothing is lost…'
                : 'Describe the task… (Enter to send, Shift+Enter for newline)'
              : 'Create a session first'
          }
          className="max-h-48 flex-1 resize-none bg-transparent px-1 py-1 text-[13px] text-zinc-100 outline-none placeholder:text-zinc-600"
        />
        <div className="flex items-center gap-1.5">
          <span
            className="hidden rounded bg-zinc-800 px-1.5 py-0.5 text-[10px] text-zinc-500 sm:inline"
            title="Permission mode of this session"
          >
            {session?.mode ?? '—'}
          </span>
          {busy ? (
            <button
              onClick={() => void pause()}
              className="rounded-lg bg-zinc-800 px-3 py-1.5 text-sm text-zinc-200 hover:bg-zinc-700"
            >
              Pause
            </button>
          ) : status === 'paused' || status === 'failed' ? (
            <button
              onClick={() => void resume()}
              className="rounded-lg bg-amber-500/90 px-3 py-1.5 text-sm font-medium text-zinc-950 hover:bg-amber-400"
            >
              Resume
            </button>
          ) : (
            <button
              onClick={() => void doSend()}
              disabled={!canSend}
              className="rounded-lg bg-amber-500/90 px-3 py-1.5 text-sm font-medium text-zinc-950 hover:bg-amber-400 disabled:cursor-not-allowed disabled:opacity-40"
            >
              Send
            </button>
          )}
        </div>
      </div>
      <div className="mt-1 flex justify-between px-1 text-[10px] text-zinc-600">
        <span>
          mode: {session?.mode ?? MODES[0]} · files the agent reads are sent to your model provider
          (nothing leaves this machine with Ollama)
        </span>
        <span>
          tokens {useApp.getState().tokens.in}↑ {useApp.getState().tokens.out}↓
        </span>
      </div>
    </div>
  );
}
