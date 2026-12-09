/** Runtime API client (§5.4/§7): one base, SSE events, honest errors. */

export type Status =
  | { state: 'running' }
  | { state: 'waiting_permission' }
  | { state: 'paused'; reason: string }
  | { state: 'done' }
  | { state: 'failed'; reason: string };

export type Msg = {
  role: 'user' | 'assistant' | 'tool';
  content: string;
  tool?: string;
  call_id?: string;
};

export type PendingPermission = {
  call_id: string;
  tool: string;
  input: unknown;
  preview: string;
  class: string;
};

export type SessionSummary = {
  id: string;
  title: string;
  status: Status;
  mode: string;
  updated: number;
  created: number;
  messages: number;
  est_tokens: number;
  parent: string | null;
  engine_alive: boolean;
};

export type SessionFull = SessionSummary & {
  workspace: string;
  messages: Msg[];
  always_allow: string[];
  todos: { content: string; status: string; activeForm: string }[];
  pending: PendingPermission | null;
  tokens_in_est: number;
  tokens_out_est: number;
};

export type Health = {
  status: string;
  version: string;
  uptime_secs: number;
  sessions: number;
  /** Usable providers in fallback order, e.g. ["gemini", "ollama"]. */
  providers: string[];
  /** "provider · model" that served the most recent turn. */
  last_provider: string;
  workspace: string;
};

export type Provider = {
  id: 'gemini' | 'openrouter' | 'ollama' | 'custom';
  enabled: boolean;
  base_url: string;
  model: string;
  text_tools: boolean;
  needs_key: boolean;
  key_set: boolean;
  key_hint: string;
  usable: boolean;
};

/** One provider as sent to the runtime; api_key omitted = keep stored key. */
export type ProviderUpdate = {
  id: Provider['id'];
  enabled?: boolean;
  base_url?: string;
  model?: string;
  text_tools?: boolean;
  api_key?: string;
};

export type Diagnostics = {
  ring: { ts: number; level: string; source: string; message: string }[];
  last_provider: string;
  uptime_secs: number;
};

export type DoctorCheck = { name: string; status: string; detail: string };

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, init);
  let body: unknown = null;
  try {
    body = await res.json();
  } catch {
    body = null;
  }
  if (!res.ok) {
    const msg =
      (body as { error?: { message?: string } } | null)?.error?.message ??
      `HTTP ${res.status}`;
    throw new Error(msg);
  }
  return body as T;
}

export type RuntimeStatus = {
  spawned: boolean;
  pid?: number | null;
  error?: string | null;
  log_path?: string | null;
  log_tail?: string;
  health_ok?: boolean | null;
};

export const api = {
  health: () => request<Health>('/health'),
  runtimeStatus: () => request<RuntimeStatus>('/runtime_status'),
  sessions: () => request<{ sessions: SessionSummary[] }>('/sessions'),
  session: (id: string) => request<SessionFull>(`/sessions/${id}`),
  create: (body: { title?: string; task?: string; mode?: string; workspace?: string }) =>
    request<{ id: string }>('/sessions', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    }),
  message: (id: string, text: string) =>
    request<{ ok: boolean }>(`/sessions/${id}/messages`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ text }),
    }),
  pause: (id: string) => request<{ ok: boolean }>(`/sessions/${id}/pause`, { method: 'POST' }),
  resume: (id: string) => request<{ ok: boolean }>(`/sessions/${id}/resume`, { method: 'POST' }),
  permission: (session_id: string, call_id: string, decision: string) =>
    request<{ ok: boolean }>('/permission', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ session_id, call_id, decision }),
    }),
  diagnostics: () => request<Diagnostics>('/diagnostics'),
  diagDump: () => request<{ ok: boolean; path: string }>('/diagnostics/dump', { method: 'POST' }),
  doctor: () => request<{ status: string; failed: number; checks: DoctorCheck[] }>('/doctor'),
  cost: (session?: string) =>
    request<{ tokens_in_est: number; tokens_out_est: number }>(
      `/cost${session ? `?session=${encodeURIComponent(session)}` : ''}`,
    ),
  providers: () => request<{ providers: Provider[]; file: string }>('/settings/providers'),
  saveProviders: (providers: ProviderUpdate[]) =>
    request<{ providers: Provider[]; file: string }>('/settings/providers', {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ providers }),
    }),
  testProvider: (id: string) =>
    request<{ ok: boolean; models_available: number; model: string | null; error: string | null }>(
      '/settings/providers/test',
      {
        method: 'POST',
        headers: { 'content-type': 'application/json' },
        body: JSON.stringify({ id }),
      },
    ),
};

export type UiEvent = Record<string, unknown> & { type: string };

/** Subscribe to /events — global, or one session's bus. Returns a closer. */
export function openEvents(onEvent: (e: UiEvent) => void, sessionId?: string): () => void {
  const url = `/events${sessionId ? `?session=${encodeURIComponent(sessionId)}` : ''}`;
  const es = new EventSource(url);
  es.onmessage = (m) => {
    try {
      onEvent(JSON.parse(m.data) as UiEvent);
    } catch {
      /* a malformed frame must not kill the stream */
    }
  };
  es.onerror = () => {
    /* EventSource retries on its own; the title bar shows runtime state */
  };
  return () => es.close();
}

/** Tauri window controls — no-ops in plain browser mode. */
export const shell = {
  isTauri: (): boolean =>
    typeof window !== 'undefined' && '__TAURI__' in (window as unknown as object),
  invoke: async (cmd: string, args?: Record<string, unknown>): Promise<unknown> => {
    const tauri = (window as unknown as { __TAURI__?: { core?: { invoke: (c: string, a?: unknown) => Promise<unknown> } } }).__TAURI__;
    if (!tauri?.core) return null;
    try {
      return await tauri.core.invoke(cmd, args);
    } catch {
      return null;
    }
  },
};
