import { useEffect, useRef } from 'react';
import { useVirtualizer } from '@tanstack/react-virtual';
import { useApp, type Item } from '../lib/store';

function Bubble({ item }: { item: Item }) {
  if (item.kind === 'banner') {
    return (
      <div
        className={`mx-3 my-1 rounded-md border px-3 py-1.5 text-xs ${
          item.level === 'error'
            ? 'border-red-500/30 bg-red-500/10 text-red-300'
            : 'border-zinc-700 bg-zinc-900 text-zinc-400'
        }`}
      >
        {item.text}
      </div>
    );
  }
  if (item.kind === 'tool') {
    return (
      <div className="mx-3 my-1 rounded-md border border-zinc-800 bg-zinc-900/70 px-3 py-2 font-mono text-[11px]">
        <div className="flex items-center justify-between">
          <span className="text-sky-400">
            {item.running ? '⟳' : item.ok === false ? '✗' : '✓'} {item.tool}
            <span className="text-zinc-600"> {item.call_id}</span>
          </span>
          <span className="text-zinc-600">
            {item.running ? 'running' : item.ms !== undefined ? `${item.ms} ms` : ''}
          </span>
        </div>
        {item.summary && !item.running && (
          <div className="mt-1 line-clamp-4 whitespace-pre-wrap text-zinc-500">{item.summary}</div>
        )}
      </div>
    );
  }
  const { msg } = item;
  if (msg.role === 'user') {
    return (
      <div className="px-4 py-2">
        <div className="text-[10px] uppercase tracking-wide text-zinc-600">
          {msg.content.startsWith('RESULT ') ? 'result' : 'you'}
        </div>
        <div className="mt-0.5 whitespace-pre-wrap rounded-lg border border-zinc-800 bg-zinc-900/70 px-3 py-2 text-[13px] text-zinc-200">
          {msg.content}
        </div>
      </div>
    );
  }
  if (msg.role === 'tool') {
    return (
      <div className="px-4 py-1">
        <div className="rounded-md bg-zinc-900/50 px-3 py-1.5 font-mono text-[11px] text-zinc-500">
          {msg.content}
        </div>
      </div>
    );
  }
  // Assistant turns that only call tools carry no text: the tool rows show them.
  if (!msg.content.trim()) return null;
  return (
    <div className="px-4 py-2">
      <div className="text-[10px] uppercase tracking-wide text-zinc-600">assistant</div>
      <div className="mt-0.5 whitespace-pre-wrap text-[13px] leading-relaxed text-zinc-100">
        {msg.content}
      </div>
    </div>
  );
}

/** Transcript (§7.3): virtualized list, streaming tail, autoscroll. */
export default function Transcript() {
  const items = useApp((s) => s.items);
  const streaming = useApp((s) => s.streaming);
  const session = useApp((s) => s.session);
  const parentRef = useRef<HTMLDivElement>(null);

  const showTail = streaming.length > 0 || session?.status.state === 'running';
  const rowCount = items.length + (showTail ? 1 : 0);
  const virtualizer = useVirtualizer({
    count: rowCount,
    getScrollElement: () => parentRef.current,
    estimateSize: () => 64,
    overscan: 8,
  });

  useEffect(() => {
    if (rowCount > 0) {
      virtualizer.scrollToIndex(rowCount - 1, { align: 'end' });
    }
  }, [rowCount, streaming, virtualizer]);

  if (items.length === 0 && !showTail) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-2 text-center text-zinc-600">
        <div className="text-4xl">◈</div>
        <p className="text-sm">
          Nothing is silent, nothing is lost — start a task and every step lands here.
        </p>
        <p className="text-xs text-zinc-700">
          Ctrl+K for the command palette · Esc pauses a running turn
        </p>
      </div>
    );
  }

  return (
    <div ref={parentRef} className="flex-1 overflow-y-auto">
      <div style={{ height: virtualizer.getTotalSize(), position: 'relative' }}>
        {virtualizer.getVirtualItems().map((vi) => {
          const idx = vi.index;
          const isStreamingRow = idx === items.length;
          return (
            <div
              key={vi.key}
              data-index={idx}
              ref={virtualizer.measureElement}
              className="absolute left-0 top-0 w-full"
              style={{ transform: `translateY(${vi.start}px)` }}
            >
              {isStreamingRow ? (
                <div className="px-4 py-2">
                  <div className="text-[10px] uppercase tracking-wide text-amber-500/80">
                    assistant · streaming
                  </div>
                  <div className="mt-0.5 whitespace-pre-wrap text-[13px] leading-relaxed text-zinc-100">
                    {streaming || <span className="inline-block animate-pulse text-zinc-500">▍</span>}
                  </div>
                </div>
              ) : (
                <Bubble item={items[idx]} />
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}
