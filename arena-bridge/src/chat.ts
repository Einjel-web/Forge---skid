/**
 * Chat driver (§4.2/§4.3) — the only place that types into LMArena.
 *
 * Honesty constraints: no stealth, no webdriver masking, no CAPTCHA solving
 * (§0). When a selector, login, or mode probe fails, this module returns an
 * explicit error code the runtime turns into a pause — never a silent
 * fallback and never a fabricated reply.
 */

import type { BridgeBrowser } from './browser';
import { forceChatMode, probeLogin } from './browser';
import { resolveSelector } from './browser';
import { measureInputLimit } from './browser';
import type { ChatRequest, Msg, Usage } from './chat_types';
import { parseReply } from './tool_parse';
import { renderPrompt } from './prompt';
import { estTokens } from './chat_types';

export class BridgeChatError extends Error {
  readonly code: string;
  readonly retryable: boolean;
  constructor(code: string, message: string, retryable = false) {
    super(message);
    this.name = 'BridgeChatError';
    this.code = code;
    this.retryable = retryable;
  }
}

export type ChatCallbacks = {
  onDelta?: (text: string) => void;
};

/** Per-conversation delivery cursor — what the page has already seen. */
const delivered = new Map<string, number>();
/** Any conversation has touched the page → later first-sends need full context. */
let pageUsed = false;

/** Test hook: reset delivery state (selftest only). */
export function _resetDeliveryState(): void {
  delivered.clear();
  pageUsed = false;
}

const POLL_MS = 300;
const STABLE_POLLS = 5; // ~1.5 s of no growth ⇒ the turn is finished
const DEFAULT_TURN_TIMEOUT_MS = Number(process.env.FORGE_TURN_TIMEOUT_MS ?? 180_000);

export async function runChat(
  browser: BridgeBrowser,
  req: ChatRequest,
  cb: ChatCallbacks = {},
): Promise<{ text: string; sentChars: number; usage: Usage }> {
  const page = browser.page;

  // 1. Land on the chat surface.
  const url = page.url();
  if (!url.startsWith('https://lmarena.ai')) {
    await page.goto('https://lmarena.ai/chat', { waitUntil: 'domcontentloaded' }).catch((e) => {
      throw new BridgeChatError('page-navigation', `could not open lmarena.ai: ${errMsg(e)}`);
    });
  }

  // 2. Login — a logged-out page would otherwise "send" into a login wall.
  const login = await probeLogin(page);
  if (!login.state) {
    throw new BridgeChatError(
      'not-logged-in',
      'LMArena reports a logged-out session — log in once in the FORGE Chrome window, then retry',
    );
  }

  // 3. Chat mode, never battle (§4.3 forceChatMode before every request).
  const mode = await forceChatMode(page);
  if (mode.outcome === 'bridge-battle-mode') {
    throw new BridgeChatError(
      'bridge-battle-mode',
      'LMArena opened Battle mode and the chat tab could not be recovered — retry, or switch to Chat in the page',
    );
  }
  if (mode.outcome === 'chat-tab-not-found') {
    throw new BridgeChatError('chat-tab-not-found', 'no Chat tab control found on the page');
  }

  // 4. Composer must resolve — placeholders mean "calibrate first".
  const composer = await resolveSelector(page, 'composer');
  if (composer.method === 'unresolved') {
    throw new BridgeChatError(
      'selector-missing',
      `composer selector is unresolved (${composer.reason}) — run Settings → Calibrate so FORGE can read the live DOM`,
    );
  }
  const composerLoc = page.locator(composer.css).first();

  // 5. Build this turn's prompt from the delivery cursor.
  const purpose = req.purpose ?? 'chat';
  const alreadySent = purpose === 'compaction' ? 0 : (delivered.get(req.conversation_id) ?? 0);
  const needsFullContext = alreadySent === 0 && pageUsed;
  const prompt = renderPrompt(req.messages, {
    workspace: req.workspace,
    // First send on a used page: full transcript so the model can re-anchor.
    alreadySent: needsFullContext ? 0 : alreadySent,
    purpose,
  });

  // 6. Input limit (measured, cached by the module) — refuse rather than
  //    silently truncate (§0 no silent fallback).
  const limit = await measureInputLimit(page).catch(() => null);
  if (limit && limit.limit !== null && limit.limit > 0 && prompt.length > limit.limit) {
    throw new BridgeChatError(
      'prompt-too-large',
      `prompt is ${prompt.length} chars but the composer limit is ${limit.limit} — compact the conversation and retry`,
      true,
    );
  }

  // 7. Fill + submit.
  const before = ((await pageInnerText(page, 'messageContainer').catch(() => null)) ?? '');
  await composerLoc.click({ timeout: 10_000 }).catch(() => undefined);
  await composerLoc.fill(prompt, { timeout: 15_000 }).catch((e) => {
    throw new BridgeChatError('composer-fill', `could not fill the composer: ${errMsg(e)}`);
  });

  const send = await resolveSelector(page, 'sendButton');
  if (send.method !== 'unresolved') {
    await page
      .locator(send.css)
      .first()
      .click({ timeout: 10_000 })
      .catch((e) => {
        throw new BridgeChatError('send-failed', `send button click failed: ${errMsg(e)}`);
      });
  } else {
    await composerLoc.press('Enter', { timeout: 10_000 }).catch((e) => {
      throw new BridgeChatError('send-failed', `Enter submit failed: ${errMsg(e)}`);
    });
  }

  // 8. Stream growth until the turn settles (§4.2: assembled text is not
  //    authoritative until the page stops growing).
  const started = Date.now();
  let last = before;
  let stable = 0;
  let emitted = 0;
  for (;;) {
    if (Date.now() - started > DEFAULT_TURN_TIMEOUT_MS) {
      throw new BridgeChatError(
        'turn-timeout',
        `no finished turn within ${Math.round(DEFAULT_TURN_TIMEOUT_MS / 1000)}s — the page may be waiting on a captcha or the model stalled`,
      );
    }
    await sleep(POLL_MS);
    const now = await pageInnerText(page, 'messageContainer').catch(() => null);
    if (now === null) continue;
    if (now !== last) {
      stable = 0;
      const grew = now.length >= last.length && now.startsWith(last.slice(0, Math.min(last.length, now.length)));
      if (grew && now.length > emitted) {
        const fragment = now.slice(emitted);
        if (fragment.length > 0) {
          cb.onDelta?.(fragment);
          emitted = now.length;
        }
      } else if (now.length > emitted) {
        // Reflowed (not a plain append): re-anchor without losing the stream.
        emitted = now.length;
        cb.onDelta?.('');
      }
      last = now;
    } else {
      stable += 1;
      if (stable >= STABLE_POLLS && now !== before) break;
      if (stable >= STABLE_POLLS * 4 && now === before) {
        throw new BridgeChatError(
          'no-reply',
          'the page never grew after submit — check the composer content and the page state',
        );
      }
    }
  }

  const finalText = last;
  const assistantTurn = extractNewText(before, finalText);
  delivered.set(req.conversation_id, req.messages.length);
  pageUsed = true;

  const sentChars = prompt.length;
  return {
    text: assistantTurn,
    sentChars,
    usage: { input_est: estTokens(sentChars), output_est: estTokens(assistantTurn.length) },
  };
}

function extractNewText(before: string, after: string): string {
  if (after.startsWith(before)) return after.slice(before.length).trim();
  return after.trim();
}

async function pageInnerText(
  page: BridgeBrowser['page'],
  key: 'messageContainer',
): Promise<string | null> {
  const res = await resolveSelector(page, key);
  if (res.method === 'unresolved') return null;
  const loc = page.locator(res.css).first();
  return (await loc.innerText().catch(() => null)) ?? null;
}

function sleep(ms: number): Promise<void> {
  return new Promise((r) => setTimeout(r, ms));
}

function errMsg(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}

/** Parse the finished turn with the shared grammar (server does this). */
export function parseTurn(text: string): ReturnType<typeof parseReply> {
  return parseReply(text);
}

export type { ChatRequest, Msg };
