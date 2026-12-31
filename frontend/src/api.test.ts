import { afterEach, expect, test, vi } from 'vitest';

import { streamRunEvents } from './api';
import type { StreamEvent } from './types';

afterEach(() => {
  vi.unstubAllGlobals();
});

test('streamRunEvents preserves blank lines in JSON encoded text deltas', async () => {
  const markdown = [
    '> Solve:',
    '>',
    '> $$',
    String.raw`\begin{cases}`,
    String.raw`3x + 2y = 13 \\`,
    String.raw`2x - 3y = 5`,
    String.raw`\end{cases}`,
    '$$',
    '',
    '---',
    '',
    '## Next problem',
  ].join('\n');
  const payload = [
    'id: 1',
    'event: delta',
    `data: ${JSON.stringify({ text: markdown })}`,
    '',
    'id: 2',
    'event: done',
    'data: ok',
    '',
    '',
  ].join('\n');
  const bytes = new TextEncoder().encode(payload);
  const splitAt = Math.floor(bytes.length / 2);
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(bytes.slice(0, splitAt));
      controller.enqueue(bytes.slice(splitAt));
      controller.close();
    },
  });
  vi.stubGlobal('fetch', vi.fn(async () => ({
    ok: true,
    body,
    statusText: 'OK',
  } as Response)));
  const events: StreamEvent[] = [];

  await streamRunEvents('run-1', 0, (event) => events.push(event));

  expect(events[0]).toEqual({
    event: 'delta',
    data: markdown,
    sequence: 1,
  });
  expect(events[1]).toEqual({
    event: 'done',
    data: 'ok',
    sequence: 2,
  });
});

test('streamRunEvents keeps blank lines inside a JSON text delta', async () => {
  const payload = [
    'event: delta',
    `data: ${JSON.stringify({ text: 'a\n\nb' })}`,
    '',
    'event: done',
    'data: ok',
    '',
    '',
  ].join('\n');
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new TextEncoder().encode(payload));
      controller.close();
    },
  });
  vi.stubGlobal('fetch', vi.fn(async () => ({
    ok: true,
    body,
    statusText: 'OK',
  } as Response)));
  const events: StreamEvent[] = [];

  await streamRunEvents('run-1', 0, (event) => events.push(event));

  expect(events[0]).toMatchObject({
    event: 'delta',
    data: 'a\n\nb',
  });
});

test('streamRunEvents forwards context compaction events while a run is active', async () => {
  const compaction = {
    source: 'automatic',
    threshold_percent: 85,
    before_tokens: 12000,
    after_tokens: 5000,
    created_at: '2026-11-26T02:00:00Z',
  };
  const payload = [
    'id: 1',
    'event: context_compacted',
    `data: ${JSON.stringify(compaction)}`,
    '',
    'id: 2',
    'event: done',
    'data: ok',
    '',
    '',
  ].join('\n');
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new TextEncoder().encode(payload));
      controller.close();
    },
  });
  vi.stubGlobal('fetch', vi.fn(async () => ({
    ok: true,
    body,
    statusText: 'OK',
  } as Response)));
  const events: StreamEvent[] = [];

  await streamRunEvents('run-1', 0, (event) => events.push(event));

  expect(events[0]).toEqual({
    event: 'context_compacted',
    data: compaction,
    sequence: 1,
  });
});

test('streamRunEvents reports malformed text deltas as stream errors', async () => {
  const payload = [
    'event: delta',
    'data: not json',
    '',
    '',
  ].join('\n');
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new TextEncoder().encode(payload));
      controller.close();
    },
  });
  vi.stubGlobal('fetch', vi.fn(async () => ({
    ok: true,
    body,
    statusText: 'OK',
  } as Response)));
  const events: StreamEvent[] = [];

  await streamRunEvents('run-1', 0, (event) => events.push(event));

  expect(events).toHaveLength(1);
  expect(events[0]).toMatchObject({
    event: 'error',
    data: 'Invalid delta stream event',
  });
});

test('stream parser accepts split CRLF, multibyte characters and optional spaces', async () => {
  const bytes = new TextEncoder().encode('id:42\r\nevent:delta\r\ndata:{"text":"你好"}\r\n\r\nevent:done\ndata:ok');
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      for (const byte of bytes) controller.enqueue(Uint8Array.of(byte));
      controller.close();
    },
  });
  vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, body })));
  const events: StreamEvent[] = [];
  await streamRunEvents('example', 0, (event) => events.push(event));
  expect(events).toEqual([{ event: 'delta', data: '你好', sequence: 42 }, { event: 'done', data: 'ok' }]);
  expect(body.locked).toBe(false);
});

test('consumer failure cancels and releases the stream without dispatching a fake protocol error', async () => {
  const cancel = vi.fn();
  const body = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(new TextEncoder().encode('event: delta\ndata: {"text":"hi"}\n\n'));
    },
    cancel,
  });
  vi.stubGlobal('fetch', vi.fn(async () => ({ ok: true, body })));
  const consume = vi.fn(() => { throw new Error('render failed'); });
  await expect(streamRunEvents('example', 0, consume)).rejects.toThrow('render failed');
  expect(consume).toHaveBeenCalledOnce();
  expect(cancel).toHaveBeenCalledOnce();
  expect(body.locked).toBe(false);
});

test('context updates are decoded from the run stream with their sequence', async () => {
  const data = { total_tokens: 134020, context_size: 272000, estimated: true };
  const payload = 'id: 17\nevent: context_usage\ndata: ' + JSON.stringify(data) + '\n\nid: 18\nevent: done\ndata: ok\n\n';
  vi.stubGlobal('fetch', vi.fn(async () => new Response(payload)));
  const events: StreamEvent[] = [];
  await streamRunEvents('run-1', 0, (event) => events.push(event));
  expect(events[0]).toEqual({ event: 'context_usage', sequence: 17, data });
});
