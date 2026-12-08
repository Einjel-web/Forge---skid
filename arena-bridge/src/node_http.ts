/**
 * node:http → hono adapter (§3 dependency rule: hono, playwright, zod only —
 * no @hono/node-server). Streams request bodies in and pipes the Response
 * (including SSE) straight back out.
 */

import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { Hono } from 'hono';

function toHeaders(req: IncomingMessage): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(req.headers)) {
    if (v === undefined) continue;
    out[k] = Array.isArray(v) ? v.join(', ') : v;
  }
  return out;
}

async function readBody(req: IncomingMessage): Promise<Buffer | undefined> {
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk as string));
  }
  return chunks.length > 0 ? Buffer.concat(chunks) : undefined;
}

async function handle(req: IncomingMessage, res: ServerResponse, app: Hono): Promise<void> {
  try {
    const method = req.method ?? 'GET';
    const host = req.headers.host ?? '127.0.0.1';
    const url = `http://${host}${req.url ?? '/'}`;
    const body = method === 'GET' || method === 'HEAD' ? undefined : await readBody(req);
    const request = new Request(url, {
      method,
      headers: toHeaders(req),
      body: body ? new Uint8Array(body) : undefined,
    });
    const response = await app.fetch(request);

    res.statusCode = response.status;
    response.headers.forEach((value, key) => {
      if (key.toLowerCase() === 'content-length') return; // streaming bodies vary
      res.setHeader(key, value);
    });

    if (!response.body) {
      res.end();
      return;
    }
    const reader = response.body.getReader();
    res.on('close', () => {
      void reader.cancel().catch(() => undefined);
    });
    for (;;) {
      const { done, value } = await reader.read();
      if (done) break;
      if (value && value.length > 0) {
        const ok = res.write(Buffer.from(value));
        if (!ok) {
          await new Promise<void>((resolve) => res.once('drain', () => resolve()));
        }
      }
    }
    res.end();
  } catch (e) {
    const message = e instanceof Error ? e.message : String(e);
    if (!res.headersSent) {
      res.statusCode = 500;
      res.setHeader('content-type', 'application/json');
    }
    res.end(JSON.stringify({ error: { code: 'bridge-adapter', message } }));
  }
}

/** Bind loopback only (§2: never exposed beyond this machine). */
export function serveHono(port: number, app: Hono, host = '127.0.0.1'): Promise<Server> {
  return new Promise((resolve, reject) => {
    const server = createServer((req, res) => {
      void handle(req, res, app);
    });
    server.once('error', reject);
    server.listen(port, host, () => resolve(server));
  });
}
