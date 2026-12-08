/**
 * Reply grammar (§4.4) — the bridge is the single owner of prompt+parse so
 * they can never drift. An assistant reply is valid iff it is EXACTLY:
 *
 *   (a) one fenced block tagged `tool` whose body is JSON
 *       {"tool": "<name>", "input": { ... }}   — nothing else around it, or
 *   (b) a reply containing a line starting `DONE:` — the final answer.
 *
 * Anything else is `invalid` with a concrete reason; the engine pushes the
 * repair prompt (§6.1, budget 2/turn → pause `model-format-drift`).
 */

export type ParseResult =
  | { kind: 'done'; text: string; reason?: undefined }
  | { kind: 'call'; tool: string; input: Record<string, unknown>; text: string; reason?: undefined }
  | { kind: 'invalid'; reason: string; text: string };

/** The 14 FORGE tools (§6.2) — kept in lockstep with runtime/src/tools. */
export const KNOWN_TOOLS: ReadonlySet<string> = new Set([
  'Read',
  'Write',
  'Edit',
  'MultiEdit',
  'Glob',
  'Grep',
  'LS',
  'Bash',
  'TodoWrite',
  'Task',
  'WebFetch',
  'WebSearch',
  'NotebookRead',
  'NotebookEdit',
]);

const FENCE_RE = /```tool[ \t]*\r?\n([\s\S]*?)```/g;

function fenceMatches(text: string): RegExpMatchArray[] {
  // Fresh regex every call — no lastIndex bleed between parses.
  const re = new RegExp(FENCE_RE.source, 'g');
  return [...text.matchAll(re)];
}

export function parseReply(raw: string): ParseResult {
  const text = typeof raw === 'string' ? raw : '';
  const fences = fenceMatches(text);

  if (fences.length === 0) {
    const idx = doneLineIndex(text);
    if (idx >= 0) {
      return { kind: 'done', text: extractDone(text, idx) };
    }
    return {
      kind: 'invalid',
      reason: 'reply had no ```tool fence and no DONE: line',
      text,
    };
  }

  if (fences.length > 1) {
    return {
      kind: 'invalid',
      reason: `reply contained ${fences.length} tool fences — exactly one is required`,
      text,
    };
  }

  const outside = text.replace(new RegExp(FENCE_RE.source, 'g'), '').trim();
  if (outside.length > 0) {
    return {
      kind: 'invalid',
      reason: 'prose outside the tool fence — the fence must be the entire reply',
      text,
    };
  }

  const body = fences[0][1].trim();
  let parsed: unknown;
  try {
    parsed = JSON.parse(body);
  } catch {
    return { kind: 'invalid', reason: 'tool fence body is not valid JSON', text };
  }
  if (typeof parsed !== 'object' || parsed === null || Array.isArray(parsed)) {
    return { kind: 'invalid', reason: 'tool fence body must be a JSON object', text };
  }
  const obj = parsed as Record<string, unknown>;
  const tool = obj.tool;
  const input = obj.input;
  if (typeof tool !== 'string' || tool.length === 0) {
    return { kind: 'invalid', reason: 'tool fence is missing a string "tool" field', text };
  }
  if (!KNOWN_TOOLS.has(tool)) {
    return { kind: 'invalid', reason: `unknown tool "${tool}"`, text };
  }
  if (typeof input !== 'object' || input === null || Array.isArray(input)) {
    return { kind: 'invalid', reason: 'tool fence is missing an "input" object', text };
  }
  return { kind: 'call', tool, input: input as Record<string, unknown>, text };
}

/** Index of a line starting with `DONE:` (−1 when absent). */
function doneLineIndex(text: string): number {
  const lines = text.split(/\r?\n/);
  let offset = 0;
  for (const line of lines) {
    if (line.startsWith('DONE:')) return offset;
    offset += line.length + 1;
  }
  return -1;
}

function extractDone(text: string, idx: number): string {
  const after = text.slice(idx + 'DONE:'.length);
  const firstLine = after.split(/\r?\n/, 1)[0].trim();
  const rest = after.slice(after.indexOf('\n') + 1);
  if (firstLine.length > 0) {
    // `DONE: one-liner` — the rest of the block continues the answer.
    return `${firstLine}${rest.length > 0 ? `\n${rest}` : ''}`.trim();
  }
  const before = text.slice(0, idx).trim();
  return rest.trim().length > 0 ? rest.trim() : before;
}
