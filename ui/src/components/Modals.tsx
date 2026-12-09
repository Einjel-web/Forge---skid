import { useEffect, useState } from 'react';
import {
  Command as CmdkRoot,
  CommandInput as CmdkInput,
  CommandList as CmdkList,
  CommandGroup as CmdkGroup,
  CommandItem as CmdkItem,
} from 'cmdk';
import { api, shell, type DoctorCheck, type Provider, type RuntimeStatus } from '../lib/api';
import { useApp } from '../lib/store';

/* ------------------------------------------------------------------ overlay */

function Overlay({ title, onClose, children, wide }: { title: string; onClose: () => void; children: React.ReactNode; wide?: boolean }) {
  return (
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/60 p-4"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div
        className={`max-h-[85vh] w-full ${wide ? 'max-w-3xl' : 'max-w-lg'} overflow-y-auto rounded-xl border border-zinc-800 bg-zinc-950 shadow-2xl`}
      >
        <div className="flex items-center justify-between border-b border-zinc-800 px-4 py-3">
          <h2 className="text-sm font-semibold text-zinc-200">{title}</h2>
          <button onClick={onClose} className="text-zinc-500 hover:text-zinc-200" aria-label="Close">
            ✕
          </button>
        </div>
        <div className="p-4">{children}</div>
      </div>
    </div>
  );
}

/* ------------------------------------------------------- permission (§7.4) */

export function PermissionModal() {
  const pending = useApp((s) => s.pending);
  const decide = useApp((s) => s.decide);
  if (!pending) return null;
  const btn = (decision: 'allow-once' | 'always' | 'deny', label: string, cls: string) => (
    <button
      key={decision}
      onClick={() => void decide(decision)}
      className={`rounded-lg px-3 py-1.5 text-sm font-medium ${cls}`}
    >
      {label}
    </button>
  );
  return (
    <div className="fixed bottom-5 right-5 z-50 w-[min(560px,92vw)] rounded-xl border border-sky-500/40 bg-zinc-950 shadow-2xl">
      <div className="flex items-center justify-between border-b border-zinc-800 px-4 py-2.5">
        <span className="text-sm font-semibold text-sky-300">
          {pending.tool} <span className="font-normal text-zinc-500">· {pending.class}</span>
        </span>
        <span className="font-mono text-[10px] text-zinc-600">{pending.call_id}</span>
      </div>
      <pre className="max-h-64 overflow-auto whitespace-pre-wrap px-4 py-3 font-mono text-[11px] leading-relaxed text-zinc-300">
        {pending.preview}
      </pre>
      <div className="flex justify-end gap-2 border-t border-zinc-800 px-4 py-3">
        {btn('deny', 'Deny', 'bg-zinc-800 text-zinc-300 hover:bg-zinc-700')}
        {btn(
          'always',
          pending.tool === 'Bash' ? 'Always allow this exact command' : `Always allow ${pending.tool}`,
          'bg-zinc-800 text-zinc-300 hover:bg-zinc-700',
        )}
        {btn('allow-once', 'Allow once', 'bg-sky-500 text-white hover:bg-sky-400')}
      </div>
    </div>
  );
}

/* ------------------------------------------------------------ new session */

export function NewTaskDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [task, setTask] = useState('');
  const [mode, setMode] = useState('default');
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);
  if (!open) return null;
  const start = async () => {
    if (!task.trim()) return;
    setBusy(true);
    setErr(null);
    try {
      await useApp.getState().newSession(task, mode);
      setTask('');
      onClose();
    } catch (e) {
      setErr(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Overlay title="New task" onClose={onClose}>
      <textarea
        value={task}
        onChange={(e) => setTask(e.target.value)}
        rows={5}
        autoFocus
        placeholder="What should FORGE do? e.g. “Add a --json flag to the stats command and cover it with tests”"
        className="w-full resize-none rounded-lg border border-zinc-800 bg-zinc-900/70 px-3 py-2 text-sm text-zinc-100 outline-none placeholder:text-zinc-600 focus:border-zinc-600"
      />
      <div className="mt-3 flex items-center gap-3">
        <label className="text-xs text-zinc-500">mode</label>
        <select
          value={mode}
          onChange={(e) => setMode(e.target.value)}
          className="rounded border border-zinc-800 bg-zinc-900 px-2 py-1 text-xs text-zinc-300"
        >
          <option value="default">default (prompt on writes/shell)</option>
          <option value="acceptEdits">acceptEdits (auto-approve file edits)</option>
          <option value="plan">plan (read-only)</option>
          <option value="bypassPermissions">bypassPermissions (catastrophic blocklist stays)</option>
        </select>
        <div className="flex-1" />
        <button
          onClick={() => void start()}
          disabled={busy || !task.trim()}
          className="rounded-lg bg-amber-500/90 px-4 py-1.5 text-sm font-medium text-zinc-950 hover:bg-amber-400 disabled:opacity-40"
        >
          {busy ? 'Starting…' : 'Start'}
        </button>
      </div>
      {err && <p className="mt-2 text-xs text-red-400">{err}</p>}
    </Overlay>
  );
}

/* --------------------------------------------------------------- settings */

export function SettingsDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const health = useApp((s) => s.health);
  const toastMsg = useApp((s) => s.toastMsg);
  const [doctor, setDoctor] = useState<DoctorCheck[] | null>(null);
  const [rt, setRt] = useState<RuntimeStatus | null>(null);
  useEffect(() => {
    if (!open) return;
    let alive = true;
    const tick = () => void api.runtimeStatus().then((r) => { if (alive) setRt(r); }).catch(() => {});
    tick();
    const id = setInterval(tick, 3000);
    return () => { alive = false; clearInterval(id); };
  }, [open]);
  if (!open) return null;
  const runDoctor = async () => {
    try {
      const r = await api.doctor();
      setDoctor(r.checks);
      toastMsg(`doctor: ${r.status} (${r.failed} failing)`);
    } catch (e) {
      toastMsg(`doctor unreachable: ${e instanceof Error ? e.message : String(e)}`);
    }
  };
  return (
    <Overlay title="Settings" onClose={onClose}>
      <dl className="space-y-2 text-xs">
        <div className="flex justify-between gap-4">
          <dt className="text-zinc-500">runtime</dt>
          <dd className="font-mono text-zinc-300">
            {health ? `v${health.version} · ${health.status}` : 'unreachable'}
          </dd>
        </div>
        <div className="flex justify-between gap-4">
          <dt className="text-zinc-500">last model</dt>
          <dd className="font-mono text-zinc-300">{health?.last_provider || '—'}</dd>
        </div>
        <div className="flex justify-between gap-4">
          <dt className="text-zinc-500">workspace</dt>
          <dd className="break-all font-mono text-zinc-300">{health?.workspace ?? '—'}</dd>
        </div>
        <div className="flex justify-between gap-4">
          <dt className="text-zinc-500">sessions</dt>
          <dd className="font-mono text-zinc-300">{health?.sessions ?? '—'}</dd>
        </div>
        <div className="flex justify-between gap-4">
          <dt className="text-zinc-500">runtime process</dt>
          <dd className="font-mono text-zinc-300">
            {rt == null
              ? 'querying…'
              : rt.health_ok
                ? `healthy · pid ${rt.pid ?? '?'}`
                : rt.spawned
                  ? 'starting…'
                  : `DOWN · ${rt.error ?? 'unknown error'}`}
          </dd>
        </div>
        {rt?.error && (
          <div className="rounded-lg border border-red-500/30 bg-red-500/10 p-2 text-[11px] text-red-300">
            Runtime error: {rt.error}
            {rt.log_tail ? (
              <pre className="mt-2 max-h-40 overflow-auto whitespace-pre-wrap break-all rounded bg-zinc-900/80 p-2 text-[10px] text-zinc-400">
                {rt.log_tail}
              </pre>
            ) : (
              <div className="mt-1 text-red-400/80">
                No runtime output yet — if this persists, antivirus is likely blocking forge-runtime.exe.
              </div>
            )}
            <div className="mt-1 text-red-400/80">Runtime log: {rt.log_path ?? '—'}</div>
          </div>
        )}
        {rt?.log_path && !rt.error && (
          <div className="flex justify-between gap-4">
            <dt className="text-zinc-500">runtime log</dt>
            <dd className="break-all font-mono text-[11px] text-zinc-400">{rt.log_path}</dd>
          </div>
        )}
      </dl>
      <ProviderSettings />
      <div className="mt-4 flex flex-wrap gap-2">
        <button
          onClick={() => void runDoctor()}
          className="rounded-lg bg-zinc-800 px-3 py-1.5 text-sm text-zinc-200 hover:bg-zinc-700"
        >
          Run doctor
        </button>
        <a
          href="/diagnostics"
          target="_blank"
          rel="noreferrer"
          className="rounded-lg bg-zinc-800 px-3 py-1.5 text-sm text-zinc-200 hover:bg-zinc-700"
        >
          Raw diagnostics
        </a>
        <button
          onClick={() => void shell.invoke('open_log')}
          className="rounded-lg bg-zinc-800 px-3 py-1.5 text-sm text-zinc-200 hover:bg-zinc-700"
          title="Open the data folder (runtime.log, sessions, state)"
        >
          Open logs folder
        </button>
      </div>
      {doctor && (
        <ul className="mt-3 space-y-1 font-mono text-[11px]">
          {doctor.map((c) => (
            <li key={c.name} className="flex gap-2">
              <span className={c.status === 'pass' ? 'text-emerald-400' : 'text-red-400'}>
                {c.status === 'pass' ? '✓' : '✗'}
              </span>
              <span className="text-zinc-400">{c.name}</span>
              <span className="text-zinc-600">{c.detail}</span>
            </li>
          ))}
        </ul>
      )}
    </Overlay>
  );
}

/* -------------------------------------------------------- model providers */

const PROVIDER_INFO: Record<Provider['id'], { name: string; hint: string; keyUrl?: string }> = {
  gemini: {
    name: 'Google Gemini',
    hint: 'Free tier with a Google account. Free-tier prompts may be used by Google to improve its products.',
    keyUrl: 'https://aistudio.google.com/apikey',
  },
  openrouter: {
    name: 'OpenRouter',
    hint: 'One key for many models; models ending in :free cost nothing but have small daily limits.',
    keyUrl: 'https://openrouter.ai/keys',
  },
  ollama: {
    name: 'Ollama (local)',
    hint: 'Runs on this computer, fully offline and private. Install Ollama and pull a model first.',
  },
  custom: {
    name: 'Custom (OpenAI-compatible)',
    hint: 'Any OpenAI-compatible endpoint, e.g. LM Studio (http://127.0.0.1:1234/v1) or a paid provider.',
  },
};

function ProviderSettings() {
  const toastMsg = useApp((s) => s.toastMsg);
  const refresh = useApp((s) => s.load);
  const [list, setList] = useState<Provider[] | null>(null);
  const [keys, setKeys] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [err, setErr] = useState<string | null>(null);

  useEffect(() => {
    api
      .providers()
      .then((r) => setList(r.providers))
      .catch((e) => setErr(e instanceof Error ? e.message : String(e)));
  }, []);

  if (err) return <p className="mt-4 text-xs text-red-400">providers: {err}</p>;
  if (!list) return <p className="mt-4 text-xs text-zinc-500">loading providers…</p>;

  const patch = (i: number, p: Partial<Provider>) =>
    setList(list.map((x, j) => (j === i ? { ...x, ...p } : x)));
  const move = (i: number, d: -1 | 1) => {
    const j = i + d;
    if (j < 0 || j >= list.length) return;
    const next = [...list];
    [next[i], next[j]] = [next[j], next[i]];
    setList(next);
  };

  const save = async () => {
    setBusy(true);
    try {
      const r = await api.saveProviders(
        list.map((p) => ({
          id: p.id,
          enabled: p.enabled,
          base_url: p.base_url,
          model: p.model,
          text_tools: p.text_tools,
          ...(keys[p.id] !== undefined ? { api_key: keys[p.id] } : {}),
        })),
      );
      setList(r.providers);
      setKeys({});
      toastMsg('model providers saved');
      void refresh();
    } catch (e) {
      toastMsg(`save failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const test = async (id: string) => {
    try {
      const r = await api.testProvider(id);
      toastMsg(r.ok ? `${id}: OK · model ${r.model}` : `${id}: ${r.error ?? 'no usable model'}`);
    } catch (e) {
      toastMsg(`${id}: ${e instanceof Error ? e.message : String(e)}`);
    }
  };

  return (
    <div className="mt-4">
      <h3 className="mb-1 text-xs font-semibold text-zinc-300">Model providers</h3>
      <p className="mb-2 text-[11px] text-zinc-500">
        Tried top to bottom; if one is rate-limited or down the next is used (shown in the title bar).
        Keys are stored only on this computer and sent only to their own provider. Save, then Test.
      </p>
      <ul className="space-y-2">
        {list.map((p, i) => {
          const info = PROVIDER_INFO[p.id];
          return (
            <li key={p.id} className="rounded-lg border border-zinc-800 bg-zinc-900/50 p-2 text-xs">
              <div className="flex items-center gap-2">
                <input
                  type="checkbox"
                  checked={p.enabled}
                  onChange={(e) => patch(i, { enabled: e.target.checked })}
                  aria-label={`enable ${info.name}`}
                />
                <span className="font-medium text-zinc-200">{info.name}</span>
                <span className={p.usable ? 'text-emerald-400' : 'text-zinc-600'}>
                  {p.usable ? 'ready' : p.needs_key && !p.key_set ? 'needs key' : 'off'}
                </span>
                <span className="flex-1" />
                <button className="px-1 text-zinc-500 hover:text-zinc-200" onClick={() => move(i, -1)} aria-label="move up">
                  ↑
                </button>
                <button className="px-1 text-zinc-500 hover:text-zinc-200" onClick={() => move(i, 1)} aria-label="move down">
                  ↓
                </button>
                <button className="rounded bg-zinc-800 px-2 py-0.5 text-zinc-300 hover:bg-zinc-700" onClick={() => void test(p.id)}>
                  Test
                </button>
              </div>
              <p className="mt-1 text-[11px] text-zinc-500">
                {info.hint}{' '}
                {info.keyUrl && (
                  <a href={info.keyUrl} target="_blank" rel="noreferrer" className="text-sky-400 hover:underline">
                    Get a key
                  </a>
                )}
              </p>
              <div className="mt-2 grid grid-cols-[90px_1fr] items-center gap-x-2 gap-y-1">
                {(p.needs_key || p.id === 'custom') && (
                  <>
                    <label className="text-zinc-500">API key</label>
                    <input
                      type="password"
                      autoComplete="off"
                      placeholder={p.key_set ? `saved (${p.key_hint}) — type to replace` : 'paste your key'}
                      value={keys[p.id] ?? ''}
                      onChange={(e) => setKeys({ ...keys, [p.id]: e.target.value })}
                      className="rounded bg-zinc-950 px-2 py-1 font-mono text-zinc-200 outline-none ring-1 ring-zinc-800 focus:ring-zinc-600"
                    />
                  </>
                )}
                {(p.id === 'ollama' || p.id === 'custom') && (
                  <>
                    <label className="text-zinc-500">Base URL</label>
                    <input
                      value={p.base_url}
                      onChange={(e) => patch(i, { base_url: e.target.value })}
                      className="rounded bg-zinc-950 px-2 py-1 font-mono text-zinc-200 outline-none ring-1 ring-zinc-800 focus:ring-zinc-600"
                    />
                  </>
                )}
                <label className="text-zinc-500">Model</label>
                <input
                  value={p.model}
                  placeholder="automatic"
                  onChange={(e) => patch(i, { model: e.target.value })}
                  className="rounded bg-zinc-950 px-2 py-1 font-mono text-zinc-200 outline-none ring-1 ring-zinc-800 focus:ring-zinc-600"
                />
              </div>
            </li>
          );
        })}
      </ul>
      <div className="mt-2 flex justify-end">
        <button
          onClick={() => void save()}
          disabled={busy}
          className="rounded-lg bg-amber-500/90 px-3 py-1.5 text-sm font-medium text-zinc-950 hover:bg-amber-400 disabled:opacity-40"
        >
          {busy ? 'Saving…' : 'Save providers'}
        </button>
      </div>
    </div>
  );
}

/* ------------------------------------------------------------ diagnostics */

export function DiagnosticsDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [diag, setDiag] = useState<Awaited<ReturnType<typeof api.diagnostics>> | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const toastMsg = useApp((s) => s.toastMsg);

  useEffect(() => {
    if (!open) return;
    let alive = true;
    const tick = () =>
      api
        .diagnostics()
        .then((d) => alive && setDiag(d))
        .catch((e) => alive && setErr(e instanceof Error ? e.message : String(e)));
    void tick();
    const id = window.setInterval(() => void tick(), 4000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [open]);

  if (!open) return null;
  return (
    <Overlay title="Diagnostics" onClose={onClose} wide>
      {err && <p className="mb-2 text-xs text-red-400">{err}</p>}
      {diag && (
        <>
          <div className="mb-3 rounded-lg border border-zinc-800 bg-zinc-900/60 p-2 font-mono text-[11px] text-zinc-400">
            last model: {diag.last_provider || '—'} · uptime {Math.round(diag.uptime_secs / 60)}m
          </div>
          <div className="max-h-80 overflow-y-auto">
            {diag.ring.length === 0 && <p className="text-xs text-zinc-600">Ring is empty — nothing has failed yet.</p>}
            {[...diag.ring].reverse().map((e, i) => (
              <div key={`${e.ts}-${i}`} className="flex gap-2 border-b border-zinc-900 py-1 font-mono text-[11px]">
                <span className="text-zinc-600">{new Date(e.ts * 1000).toLocaleTimeString()}</span>
                <span
                  className={
                    e.level === 'fatal' || e.level === 'error'
                      ? 'text-red-400'
                      : e.level === 'warn'
                        ? 'text-amber-400'
                        : 'text-zinc-500'
                  }
                >
                  {e.level}
                </span>
                <span className="text-zinc-600">{e.source}</span>
                <span className="flex-1 text-zinc-300">{e.message}</span>
              </div>
            ))}
          </div>
          <button
            onClick={() =>
              void api
                .diagDump()
                .then((r) => toastMsg(`dump written: ${r.path}`))
                .catch((e) => toastMsg(String(e)))
            }
            className="mt-3 rounded-lg bg-zinc-800 px-3 py-1.5 text-sm text-zinc-200 hover:bg-zinc-700"
          >
            Write dump file
          </button>
        </>
      )}
    </Overlay>
  );
}

/* ------------------------------------------------------- command palette */

export function CommandPalette({ open, onClose }: { open: boolean; onClose: () => void }) {
  const setModal = useApp((s) => s.setModal);
  const select = useApp((s) => s.select);
  const pause = useApp((s) => s.pause);
  const resume = useApp((s) => s.resume);
  const sessions = useApp((s) => s.sessions);
  const [newOpen, setNewOpen] = useState(false);

  useEffect(() => {
    if (!open) setNewOpen(false);
  }, [open]);

  if (!open) return null;

  const run = (fn: () => void) => {
    fn();
    onClose();
  };

  return (
    <div
      className="fixed inset-0 z-50 flex items-start justify-center bg-black/60 pt-[15vh]"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="w-full max-w-xl overflow-hidden rounded-xl border border-zinc-800 bg-zinc-950 shadow-2xl">
        {newOpen ? (
          <NewTaskDialog open onClose={() => setNewOpen(false)} />
        ) : (
          <CmdkRoot loop label="FORGE commands">
            <CmdkInput
              placeholder="Type a command or session title…"
              className="w-full border-b border-zinc-800 bg-transparent px-4 py-3 text-sm text-zinc-100 outline-none placeholder:text-zinc-600"
              autoFocus
            />
            <CmdkList className="max-h-72 overflow-y-auto p-2">
              <CmdkGroup heading="actions" className="text-[10px] uppercase tracking-wide text-zinc-600">
                <CmdkItem
                  value="new task"
                  onSelect={() => run(() => setNewOpen(true))}
                  className="cursor-pointer rounded px-3 py-2 text-sm text-zinc-200 aria-selected:bg-zinc-900"
                >
                  New task…
                </CmdkItem>
                <CmdkItem
                  value="pause"
                  onSelect={() => run(() => void pause())}
                  className="cursor-pointer rounded px-3 py-2 text-sm text-zinc-200 aria-selected:bg-zinc-900"
                >
                  Pause active session (Esc)
                </CmdkItem>
                <CmdkItem
                  value="resume"
                  onSelect={() => run(() => void resume())}
                  className="cursor-pointer rounded px-3 py-2 text-sm text-zinc-200 aria-selected:bg-zinc-900"
                >
                  Resume active session
                </CmdkItem>
                <CmdkItem
                  value="settings"
                  onSelect={() => run(() => setModal('settings', true))}
                  className="cursor-pointer rounded px-3 py-2 text-sm text-zinc-200 aria-selected:bg-zinc-900"
                >
                  Open settings (model providers, doctor)
                </CmdkItem>
                <CmdkItem
                  value="diagnostics"
                  onSelect={() => run(() => setModal('diag', true))}
                  className="cursor-pointer rounded px-3 py-2 text-sm text-zinc-200 aria-selected:bg-zinc-900"
                >
                  Open diagnostics
                </CmdkItem>
              </CmdkGroup>
              <CmdkGroup heading="sessions" className="text-[10px] uppercase tracking-wide text-zinc-600">
                {sessions.map((s) => (
                  <CmdkItem
                    key={s.id}
                    value={`session ${s.title} ${s.id}`}
                    onSelect={() => run(() => void select(s.id))}
                    className="cursor-pointer rounded px-3 py-2 text-sm text-zinc-300 aria-selected:bg-zinc-900"
                  >
                    {s.title}
                  </CmdkItem>
                ))}
              </CmdkGroup>
            </CmdkList>
          </CmdkRoot>
        )}
      </div>
    </div>
  );
}
