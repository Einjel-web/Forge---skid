/** Global app store (zustand): sessions, transcript, UI flags. */

import { create } from 'zustand';
import {
  api,
  openEvents,
  type Health,
  type Msg,
  type PendingPermission,
  type SessionFull,
  type SessionSummary,
  type Status,
  type UiEvent,
} from './api';

export type ToolCard = {
  kind: 'tool';
  call_id: string;
  tool: string;
  ok?: boolean;
  summary?: string;
  ms?: number;
  running: boolean;
};

export type Item =
  | { kind: 'msg'; msg: Msg }
  | ToolCard
  | { kind: 'banner'; level: 'info' | 'error'; text: string };

type State = {
  health: Health | null;
  sessions: SessionSummary[];
  activeId: string | null;
  session: SessionFull | null;
  items: Item[];
  streaming: string;
  pending: PendingPermission | null;
  tokens: { in: number; out: number };
  mode: string;
  settingsOpen: boolean;
  diagOpen: boolean;
  paletteOpen: boolean;
  toast: string | null;
  load: () => Promise<void>;
  refreshSessions: () => Promise<void>;
  select: (id: string | null) => Promise<void>;
  newSession: (task: string, mode: string) => Promise<void>;
  send: (text: string) => Promise<void>;
  pause: () => Promise<void>;
  resume: () => Promise<void>;
  decide: (decision: 'allow-once' | 'always' | 'deny') => Promise<void>;
  setModal: (which: 'settings' | 'diag' | 'palette', open: boolean) => void;
  toastMsg: (text: string) => void;
};

let closeEvents: (() => void) | null = null;

function applyEvent(s: State, e: UiEvent): Partial<State> {
  switch (e.type) {
    case 'message': {
      const msg = e.msg as Msg;
      const items = [...s.items, { kind: 'msg' as const, msg }];
      // A user RESULT line answers a tool card — flip it to done.
      if (msg.role === 'user' && msg.content.startsWith('RESULT ')) {
        const call = msg.content.split(' ')[1];
        for (let i = items.length - 2; i >= 0; i--) {
          const it = items[i];
          if (it.kind === 'tool' && it.call_id === call && it.running) {
            items[i] = { ...it, running: false, ok: msg.content.includes(' ok —'), summary: msg.content };
            break;
          }
        }
      }
      return { items, streaming: '' };
    }
    case 'delta':
      return { streaming: s.streaming + (String(e.text ?? '')) };
    case 'tool_start':
      return {
        items: [
          ...s.items,
          {
            kind: 'tool',
            call_id: String(e.call_id ?? ''),
            tool: String(e.tool ?? 'tool'),
            running: true,
          },
        ],
        streaming: '',
      };
    case 'tool_end':
      return {
        items: s.items.map((it) =>
          it.kind === 'tool' && it.call_id === e.call_id
            ? { ...it, running: false, ok: Boolean(e.ok), ms: Number(e.ms ?? 0), summary: String(e.summary ?? '') }
            : it,
        ),
      };
    case 'status':
      return { pending: null, session: s.session ? { ...s.session, status: e.status as Status } : s.session };
    case 'permission':
      return {
        pending: {
          call_id: String(e.call_id ?? ''),
          tool: String(e.tool ?? ''),
          input: e.input,
          preview: String(e.preview ?? ''),
          class: String(e.class ?? ''),
        },
      };
    case 'tokens':
      return { tokens: { in: s.tokens.in + Number(e.in ?? 0), out: s.tokens.out + Number(e.out ?? 0) } };
    case 'error':
      return {
        items: [...s.items, { kind: 'banner', level: 'error', text: `${e.code}: ${e.message}` }],
      };
    case 'paused':
      return { items: [...s.items, { kind: 'banner', level: 'info', text: `paused — ${e.reason}` }] };
    case 'rate_limited':
      return {
        items: [
          ...s.items,
          { kind: 'banner', level: 'info', text: `rate-limited — retrying in ${String(e.retry_in_secs)}s` },
        ],
      };
    case 'provider': {
      const from = Array.isArray(e.fallback_from) ? (e.fallback_from as string[]) : [];
      if (from.length === 0) return {};
      return {
        items: [
          ...s.items,
          {
            kind: 'banner',
            level: 'info',
            text: `answered by ${String(e.provider)} (${String(e.model)}) after: ${from.join(' | ')}`,
          },
        ],
      };
    }
    case 'done':
      return { streaming: '' };
    default:
      return {};
  }
}

export const useApp = create<State>((set, get) => ({
  health: null,
  sessions: [],
  activeId: null,
  session: null,
  items: [],
  streaming: '',
  pending: null,
  tokens: { in: 0, out: 0 },
  mode: 'default',
  settingsOpen: false,
  diagOpen: false,
  paletteOpen: false,
  toast: null,

  load: async () => {
    try {
      const [health, sessions] = await Promise.all([api.health(), api.sessions()]);
      set({ health, sessions: sessions.sessions });
    } catch (e) {
      set({ toast: e instanceof Error ? e.message : String(e) });
    }
  },

  refreshSessions: async () => {
    try {
      const r = await api.sessions();
      set({ sessions: r.sessions });
    } catch {
      /* status strip already shows reachability */
    }
  },

  select: async (id) => {
    closeEvents?.();
    closeEvents = null;
    if (!id) {
      set({ activeId: null, session: null, items: [], streaming: '', pending: null, tokens: { in: 0, out: 0 } });
      return;
    }
    try {
      const session = await api.session(id);
      const items: Item[] = session.messages.map((msg) => ({ kind: 'msg', msg }));
      set({
        activeId: id,
        session,
        items,
        streaming: '',
        pending: session.pending,
        mode: session.mode,
        tokens: { in: session.tokens_in_est, out: session.tokens_out_est },
      });
      closeEvents = openEvents((e) => {
        const patch = applyEvent(get(), e);
        if (Object.keys(patch).length > 0) set(patch as Partial<State>);
        if (e.type === 'status' || e.type === 'session.status') void get().refreshSessions();
        // Which model served the turn (and any fallback) shows in the title bar.
        if (e.type === 'provider') void get().load();
      }, id);
    } catch (e) {
      set({ toast: e instanceof Error ? e.message : String(e) });
    }
  },

  newSession: async (task, mode) => {
    const r = await api.create({ task, mode, title: task.slice(0, 60) });
    await get().refreshSessions();
    await get().select(r.id);
  },

  send: async (text) => {
    const id = get().activeId;
    if (!id || !text.trim()) return;
    await api.message(id, text);
    set({
      items: [...get().items, { kind: 'msg', msg: { role: 'user', content: text } }],
      streaming: '',
    });
    await get().refreshSessions();
  },

  pause: async () => {
    const id = get().activeId;
    if (!id) return;
    try {
      await api.pause(id);
    } catch (e) {
      set({ toast: e instanceof Error ? e.message : String(e) });
    }
  },

  resume: async () => {
    const id = get().activeId;
    if (!id) return;
    try {
      await api.resume(id);
      const cur = get().session;
      set({
        items: [...get().items, { kind: 'banner', level: 'info', text: 'resumed' }],
        session: cur ? { ...cur, status: { state: 'running' as const } } : null,
      });
      await get().refreshSessions();
    } catch (e) {
      set({ toast: e instanceof Error ? e.message : String(e) });
    }
  },

  decide: async (decision) => {
    const { pending, activeId } = get();
    if (!pending || !activeId) return;
    try {
      await api.permission(activeId, pending.call_id, decision);
      set({ pending: null });
    } catch (e) {
      set({ toast: e instanceof Error ? e.message : String(e) });
    }
  },

  setModal: (which, open) =>
    set(
      which === 'settings'
        ? { settingsOpen: open }
        : which === 'diag'
          ? { diagOpen: open }
          : { paletteOpen: open },
    ),

  toastMsg: (text) => {
    set({ toast: text });
    setTimeout(() => {
      if (get().toast === text) set({ toast: null });
    }, 6000);
  },
}));
