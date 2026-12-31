import type { StreamEvent } from '../types';
import { parseJsonStreamEvent } from '../apiSchemas';
import { apiAuthorizationHeaders } from '../apiAuth';
import { readError } from './client';

export async function streamRunEvents(
  runId: string,
  after: number,
  onEvent: (event: StreamEvent) => void,
  signal?: AbortSignal,
): Promise<void> {
  const response = await fetch(`/api/runs/${encodeURIComponent(runId)}/events?after=${encodeURIComponent(String(after))}`, {
    signal,
    headers: apiAuthorizationHeaders(),
  });
  if (!response.ok || !response.body) {
    throw new Error(await readError(response));
  }
  await consumeEventStream(response.body, onEvent);
}

async function consumeEventStream(
  body: ReadableStream<Uint8Array>,
  onEvent: (event: StreamEvent) => void,
): Promise<void> {
  const reader = body.getReader();
  const decoder = new TextDecoder();
  const boundary = /\r?\n\r?\n/g;
  let buffer = '';
  let completed = false;

  function emit(raw: string) {
    const parsed = parseEvent(raw);
    if (!parsed) return;
    const { event } = parsed;
    if (event === 'done' || event === 'error' || event === 'cancelled') completed = true;
    // Errors from consumers are not malformed network data.
    onEvent(parsed);
  }

  try {
    while (true) {
      const { value, done } = await reader.read();
      if (done) break;
      // Revisit at most the three characters of a split CRLF separator.
      boundary.lastIndex = Math.max(0, buffer.length - 3);
      buffer += decoder.decode(value, { stream: true });
      let start = 0;
      let match;
      while ((match = boundary.exec(buffer))) {
        emit(buffer.slice(start, match.index));
        start = boundary.lastIndex;
      }
      buffer = buffer.slice(start);
    }
    buffer += decoder.decode();
    if (buffer.trim()) emit(buffer);
    if (!completed) throw new Error('Stream ended before completion');
  } catch (cause) {
    await reader.cancel().catch(() => undefined);
    throw cause;
  } finally {
    reader.releaseLock();
  }
}

function parseEvent(raw: string): StreamEvent | undefined {
  let event = '';
  let sequence: number | undefined;
  const parts: string[] = [];
  for (const line of raw.split(/\r?\n/)) {
    const colon = line.indexOf(':');
    if (colon <= 0) continue;
    const value = line.slice(colon + (line[colon + 1] === ' ' ? 2 : 1));
    switch (line.slice(0, colon)) {
      case 'event': event = value; break;
      case 'id': sequence = value && Number.isFinite(Number(value)) ? Number(value) : undefined; break;
      case 'data': parts.push(value); break;
    }
  }
  const data = parts.join('\n');
  if (event === 'done' || event === 'cancelled' || event === 'error') {
    return { event, data, sequence };
  }

  if (event === 'delta' || event === 'reasoning_delta') {
    try {
      return { event, data: decodeTextStreamData(data), sequence };
    } catch {
      return { event: 'error', data: 'Invalid ' + event + ' stream event', sequence };
    }
  }

  if (
    event === 'user'
    || event === 'assistant'
    || event === 'usage'
    || event === 'context_usage'
    || event === 'context_compacted'
    || event === 'phase'
    || event === 'retry'
    || event === 'tool_call_started'
    || event === 'tool_call_args_delta'
    || event === 'tool_call'
    || event === 'tool_result'
    || event === 'approval_required'
    || event === 'plan_mode_interaction'
  ) {
    try {
      return parseJsonStreamEvent(event, data, sequence);
    } catch {
      return { event: 'error', data: 'Invalid ' + event + ' stream event', sequence };
    }
  }
  return undefined;
}

/** Text deltas are always `{"text": "..."}` JSON; anything else is malformed. */
function decodeTextStreamData(data: string): string {
  const decoded: unknown = JSON.parse(data);
  if (
    decoded
    && typeof decoded === 'object'
    && typeof (decoded as { text?: unknown }).text === 'string'
  ) {
    return (decoded as { text: string }).text;
  }
  throw new Error('Malformed text delta payload');
}
