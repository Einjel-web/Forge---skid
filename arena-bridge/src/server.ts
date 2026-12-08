/**
 * Bridge HTTP surface (§4): hono app on 127.0.0.1:20140.
 *
 *   GET  /health              liveness + throttle/queue state
 *   GET  /diagnostics         calibrated · chrome presence · mode · selectors
 *   GET  /v1/models           honest: FORGE does not name models it cannot verify
 *   GET  /v1/repair-prompt    the repair text the engine pushes (§6.1)
 *   POST /calibrate           fill SEL from the live DOM (§5.2, no messages)
 *   POST /v1/chat/completions SSE: delta* → done {text, parse, usage} | error
 *
 * Single-flight (queue) + 429 honouring (throttle). Every failure is an
 * explicit code the runtime turns into a pause — never a silent fallback.
 */

import { Hono } from 'hono';
import { streamSSE } from 'hono/streaming';
import { z } from 'zod';

import { BridgeChatError, runChat } from './chat';
import { launchBridgeBrowser, probeChromePresence, type BridgeBrowser } from './browser';
import { REPAIR_PROMPT } from './prompt';
import { gateStatus, loadSel, SELECTOR_KEYS, type SelectorMap } from './selectors';
import { parseReply } from './tool_parse';
import { SerialQueue } from './queue';
import { Throttle } from './throttle';
import { VERSION } from './version';

export type BridgeCtx = {
  throttle: Throttle;
  queue: SerialQueue;
  browser: BridgeBrowser | null;
  launching: Promise<BridgeBrowser> | null;
};

export function createBridgeCtx(): BridgeCtx {
  return { throttle: new Throttle(), queue: new SerialQueue(), browser: null, launching: null };
}

async function ensureBrowser(ctx: BridgeCtx): Promise<BridgeBrowser> {
  if (ctx.browser) return ctx.browser;
  if (!ctx.launching) {
    ctx.launching = launchBridgeBrowser()
      .then((b) => {
        ctx.browser = b;
        return b;
      })
      .finally(() => {
        ctx.launching = null;
      });
  }
  return ctx.launching;
}

const MsgSchema = z.object({
  role: z.enum(['user', 'assistant', 'tool']),
  content: z.string(),
  tool: z.string().optional(),
  call_id: z.string().optional(),
});

const ChatBodySchema = z.object({
  mode: z.literal('chat'),
  conversation_id: z.string().min(1),
  messages: z.array(MsgSchema).min(1),
  workspace: z.string().min(1),
  purpose: z.enum(['chat', 'compaction']).optional(),
  repair_count: z.number().int().min(0).optional(),
});

function errJson(status: number, code: string, message: string, extra: Record<string, unknown> = {}) {
  return new Response(JSON.stringify({ error: { code, message }, ...extra }), {
    status,
    headers: { 'content-type': 'application/json' },
  });
}

export function createApp(ctx: BridgeCtx): Hono {
  const app = new Hono();

  app.get('/health', (c) =>
    c.json({
      ok: true,
      service: 'forge-bridge',
      version: VERSION,
      mode: 'chat',
      throttle: ctx.throttle.snapshot(),
      queue_pending: ctx.queue.pending,
      browser: ctx.browser ? 'running' : 'not-started',
    }),
  );

  app.get('/diagnostics', (c) => {
    const { filled, placeholders, absent } = gateStatus(loadSel());
    return c.json({
      version: VERSION,
      mode: 'chat',
      calibrated: placeholders.length === 0,
      selectors: {
        filled: filled.length,
        placeholder: placeholders.length,
        absent: absent.length,
        total: SELECTOR_KEYS.length,
      },
      chrome: probeChromePresence(),
      browser: ctx.browser ? 'running' : 'not-started',
      throttle: ctx.throttle.snapshot(),
      queue_pending: ctx.queue.pending,
    });
  });

  app.get('/v1/models', (c) =>
    c.json({
      models: [],
      note: 'FORGE does not name models it cannot verify from the live page (§0: no fictional names)',
    }),
  );

  app.get('/v1/repair-prompt', (c) => c.json({ text: REPAIR_PROMPT }));

  // Calibration (§5.2): reads the live DOM and writes SEL — sends no messages.
  app.post('/calibrate', async (c) => {
    try {
      const browser = await ensureBrowser(ctx);
      const page = browser.page;
      const url = page.url();
      if (!url.startsWith('https://lmarena.ai')) {
        await page.goto('https://lmarena.ai/chat', { waitUntil: 'domcontentloaded' });
      }
      const { applyConfidentSuggestions } = await import('../scripts/inspect-lib');
      const applied = await applyConfidentSuggestions(page);
      const selectors: SelectorMap = loadSel();
      return c.json({ ok: true, applied, selectors });
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      return errJson(503, 'calibrate-failed', msg);
    }
  });

  // The planner turn (§4.2/§4.4).
  app.post('/v1/chat/completions', async (c) => {
    let body: z.infer<typeof ChatBodySchema>;
    try {
      body = ChatBodySchema.parse(await c.req.json());
    } catch (e) {
      return errJson(400, 'bad-request', e instanceof Error ? e.message : 'invalid JSON body');
    }

    if (ctx.throttle.isBlocked()) {
      return errJson(429, 'rate-limited', 'bridge throttle active', {
        retry_after: ctx.throttle.retryAfterSecs(),
      });
    }

    return streamSSE(c, async (stream) => {
      try {
        const outcome = await ctx.queue.run(async () => {
          const browser = await ensureBrowser(ctx);
          let latest = '';
          const res = await runChat(browser, body, {
            onDelta: (t) => {
              latest = t;
              void stream
                .writeSSE({ event: 'delta', data: JSON.stringify({ text: t }) })
                .catch(() => undefined);
            },
          });
          return { ...res, latest };
        });
        ctx.throttle.observeSuccess();
        const parse = parseReply(outcome.text);
        await stream.writeSSE({
          event: 'done',
          data: JSON.stringify({
            text: outcome.text,
            parse:
              parse.kind === 'call'
                ? { kind: 'call', tool: parse.tool, input: parse.input }
                : parse.kind === 'done'
                  ? { kind: 'done' }
                  : { kind: 'invalid', reason: parse.reason },
            usage: outcome.usage,
          }),
        });
      } catch (e) {
        const code = e instanceof BridgeChatError ? e.code : 'bridge-error';
        const message = e instanceof Error ? e.message : String(e);
        await stream
          .writeSSE({ event: 'error', data: JSON.stringify({ code, message }) })
          .catch(() => undefined);
      }
    });
  });

  return app;
}
