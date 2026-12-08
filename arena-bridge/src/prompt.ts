/**
 * Prompt protocol (§4.4) — single source of truth, imported by the engine's
 * repair-prompt fetch and by chat.ts at send time. Nothing here may contain
 * forbidden strings (§11) or claims about models/versions (§0).
 */

import type { Msg } from './chat_types';

/** Injected into the FIRST user message, once per conversation. */
export const BRIEF_MARKER = '[FORGE-BRIEF v1]';

export function brief(workspace: string): string {
  return `${BRIEF_MARKER}
You are FORGE's planner, reasoning inside a live LMArena chat. FORGE (running on this machine) sends you messages and executes exactly what you ask, then returns results.

Reply grammar — exactly one of these, nothing else:
1. ONE fenced block tagged "tool" whose body is JSON: {"tool":"<name>","input":{...}} — no prose before or after the fence.
2. A final answer: a line starting with "DONE:" (the answer may follow on that line or below it).

Rules:
- Wait for a line starting "RESULT" before your next tool call. One call per reply.
- Use only tools from this list: Read, Write, Edit, MultiEdit, Glob, Grep, LS, Bash, TodoWrite, Task, WebFetch, WebSearch, NotebookRead, NotebookEdit.
- Paths are relative to the workspace unless absolute: ${workspace}
- Edits must match exactly once; include surrounding context when ambiguous.
- If a RESULT reports an error, adapt and continue — never repeat a failing call unchanged.
- Keep the conversation on task; your replies are executed literally.`;
}

/**
 * Fold the brief into the first user message (idempotent — the marker makes
 * re-folds detectable no-ops, §4.4).
 */
export function foldBrief(messages: readonly Msg[], workspace: string): Msg[] {
  const out = messages.map((m) => ({ ...m }));
  const firstUser = out.find((m) => m.role === 'user');
  if (!firstUser) return out;
  if (firstUser.content.includes(BRIEF_MARKER)) return out;
  firstUser.content = `${brief(workspace)}\n\n${firstUser.content}`;
  return out;
}

/** Repair prompt (§6.1) — the engine fetches this from /v1/repair-prompt. */
export const REPAIR_PROMPT =
  'Your previous reply did not contain exactly one fenced tool call block (tagged "tool") or a DONE: line. Reply again with exactly ONE of: a single ```tool fence containing {"tool":"...","input":{...}} as your entire reply, or a reply whose final answer starts with a line beginning "DONE:". No other text. Wait for RESULT before your next call.';

/** Compaction instruction (§6.1): one bridge call, same throttle. */
export const COMPACTION_INSTRUCTION =
  'Summarize the conversation so far for continuation: preserve the task goal, decisions, file paths, pending steps, and errors. Be concise and complete. End with the line "DONE: <summary>" and nothing else.';

/**
 * Render what goes into the composer for this turn.
 * - First send of a conversation: full transcript (brief folded in).
 * - Subsequent sends: only the messages not yet delivered (the page already
 *   holds the earlier exchange).
 * - Purpose "compaction": the whole transcript + the compaction instruction.
 */
export function renderPrompt(
  messages: readonly Msg[],
  opts: { workspace: string; alreadySent: number; purpose: 'chat' | 'compaction' },
): string {
  if (opts.purpose === 'compaction') {
    const folded = foldBrief(messages, opts.workspace);
    const transcript = folded.map((m) => line(m)).join('\n');
    return `${transcript}\n${COMPACTION_INSTRUCTION}`;
  }
  const folded = foldBrief(messages, opts.workspace);
  const fresh = folded.slice(Math.min(opts.alreadySent, folded.length));
  if (fresh.length === 0) {
    throw new Error('renderPrompt: nothing new to send (call counter ahead of transcript)');
  }
  return fresh.map((m) => line(m)).join('\n');
}

function line(m: Msg): string {
  if (m.role === 'tool') {
    const tool = m.tool ? ` ${m.tool}` : '';
    return `[result${tool}]\n${m.content}`;
  }
  if (m.role === 'assistant') {
    return `[assistant]\n${m.content}`;
  }
  return m.content;
}
