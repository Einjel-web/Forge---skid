/** Wire types shared by prompt.ts / chat.ts / server.ts. */

export type Msg = {
  role: 'user' | 'assistant' | 'tool';
  content: string;
  tool?: string;
  call_id?: string;
};

export type ChatRequest = {
  mode: 'chat';
  conversation_id: string;
  messages: Msg[];
  workspace: string;
  purpose?: 'chat' | 'compaction';
  repair_count?: number;
};

export type Usage = { input_est: number; output_est: number };

export type ParsePayload =
  | { kind: 'done' }
  | { kind: 'invalid'; reason: string }
  | { kind: 'call'; tool: string; input: Record<string, unknown> };

export function estTokens(chars: number): number {
  return Math.ceil(chars / 4);
}
