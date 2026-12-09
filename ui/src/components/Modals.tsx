import { useEffect, useState } from 'react';
import {
  Command as CmdkRoot,
  CommandInput as CmdkInput,
  CommandList as CmdkList,
  CommandGroup as CmdkGroup,
  CommandItem as CmdkItem,
} from 'cmdk';
import { api, shell, type DoctorCheck, type RuntimeStatus } from '../lib/api';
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
        {btn('always', `Always allow ${pending.tool}`, 'bg-zinc-800 text-zinc-300 hover:bg-zinc-700')}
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
  const [calibrating, setCalibrating] = useState(false);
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
  const calibrate = async () => {
    setCalibrating(true);
    try {
      const r = await api.calibrate();
      toastMsg(`calibrated: ${r.applied.length} selector(s) updated`);
    } catch (e) {
      toastMsg(`calibrate failed: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setCalibrating(false);
    }
  };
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
          <dt className="text-zinc-500">bridge</dt>
          <dd className="font-mono text-zinc-300">
            {health ? `${health.bridge.url} · ${health.bridge.reason}` : '—'}
          </dd>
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
      <div className="mt-4 flex flex-wrap gap-2">
        <button
          onClick={() => void calibrate()}
          disabled={calibrating}
          className="rounded-lg bg-amber-500/90 px-3 py-1.5 text-sm font-medium text-zinc-950 hover:bg-amber-400 disabled:opacity-40"
          title="Reads the live LMArena DOM and saves selectors — sends no messages (§5.2)"
        >
          {calibrating ? 'Calibrating…' : 'Calibrate selectors'}
        </button>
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
            bridge: {diag.bridge.healthy ? 'healthy' : 'unhealthy'} · restarts {diag.bridge.restarts} ·{' '}
            {diag.bridge.reason} · uptime {Math.round(diag.uptime_secs / 60)}m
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
                  Open settings (calibrate, doctor)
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
