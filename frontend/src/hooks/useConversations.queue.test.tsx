import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../i18n';
import { useConversations } from './useConversations';
import * as api from '../api';
import type { AgentRun, Conversation, StreamEvent } from '../types';

const conversationA: Conversation = {
  id: 'conv-a', agent_id: 'agent-a', title: 'A', message_count: 1, is_pinned: false, goal_mode: false,
  created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z',
};
const conversationB: Conversation = {
  id: 'conv-b', agent_id: 'agent-a', title: 'B', message_count: 1, is_pinned: false, goal_mode: false,
  created_at: '2026-12-03T00:01:00Z', updated_at: '2026-12-03T00:01:00Z',
};
const usage = { input_tokens: 0, output_tokens: 0, cache_write_tokens: 0, cache_read_tokens: 0, total_tokens: 0, cost_usd: 0 };

function runningRun(id: string, conversationId: string): AgentRun {
  return { id, agent_id: 'agent-a', conversation_id: conversationId, status: 'running', latest_sequence: 0, created_at: '2026-12-03T00:00:00Z' };
}

function renderConversations() {
  return renderHook(() => useConversations({
    activeAgentId: 'agent-a',
    newConversationTitle: 'New conversation',
    imageOnlyConversationTitle: 'Image',
    imageAttachmentTitleNote: 'Image attached',
    runCancelledMessage: 'Cancelled',
    runInterruptedMessage: 'Interrupted',
  }), { wrapper: I18nProvider });
}

vi.mock('../api', async (original) => ({
  ...await original<typeof import('../api')>(),
  listConversations: vi.fn(),
  listActiveAgentRuns: vi.fn(),
  readActiveConversationRun: vi.fn(),
  readConversationMessages: vi.fn(),
  readConversationUsage: vi.fn(),
  generateConversationTitle: vi.fn(),
  createConversation: vi.fn(),
  createMessageRun: vi.fn(),
  steerMessageRun: vi.fn(),
  cancelMessageRun: vi.fn(),
  deleteConversation: vi.fn(),
  updateConversation: vi.fn(),
  streamRunEvents: vi.fn(),
}));

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.clear();
  vi.mocked(api.listConversations).mockResolvedValue([conversationA, conversationB]);
  vi.mocked(api.listActiveAgentRuns).mockResolvedValue([]);
  vi.mocked(api.readActiveConversationRun).mockResolvedValue(null);
  vi.mocked(api.readConversationMessages).mockResolvedValue({ messages: [], has_more: false, usage });
  vi.mocked(api.readConversationUsage).mockResolvedValue(usage);
  vi.mocked(api.generateConversationTitle).mockResolvedValue(conversationA);
  vi.mocked(api.createMessageRun).mockResolvedValue(runningRun('run-1', 'conv-a'));
  vi.mocked(api.streamRunEvents).mockResolvedValue(undefined);
});

test('drains a queued follow-up after the run completes even when context compacted and goal mode is on', async () => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  vi.mocked(api.createMessageRun)
    .mockResolvedValueOnce(runningRun('run-1', 'conv-a'))
    .mockResolvedValueOnce(runningRun('run-2', 'conv-a'));
  vi.mocked(api.streamRunEvents).mockImplementation(async (runId, _after, onEvent) => {
    if (runId !== 'run-1') return;
    onEvent({
      event: 'context_compacted',
      data: { source: 'automatic', threshold_percent: 90, before_tokens: 9000, after_tokens: 1200, created_at: '2026-12-03T00:02:00Z' },
    } as StreamEvent);
    await held;
    onEvent({ event: 'done', data: {} } as StreamEvent);
  });

  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let firstSend!: Promise<void>;
  act(() => {
    firstSend = result.current.send('first reply', 'agent-a', true, [], 'off', undefined, [], false, undefined, true);
  });
  await waitFor(() => expect(result.current.isSending).toBe(true));
  act(() => {
    result.current.enqueueMessage('queued follow-up', 'agent-a', true, [], 'off', [], false, undefined, true);
  });
  expect(result.current.pendingMessages).toHaveLength(1);

  await act(async () => {
    release();
    await firstSend;
  });

  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalledTimes(2));
  const secondSend = vi.mocked(api.createMessageRun).mock.calls[1];
  expect(secondSend[0]).toBe('conv-a');
  expect(secondSend[1]).toBe('queued follow-up');
  expect(secondSend[10]).toBe(true);
  await waitFor(() => expect(result.current.pendingMessages).toHaveLength(0));
});

test('keeps a queued message when switching conversations and sends it when returning after the run finished', async () => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => { release = resolve; });
  vi.mocked(api.createMessageRun)
    .mockResolvedValueOnce(runningRun('run-1', 'conv-a'))
    .mockResolvedValueOnce(runningRun('run-2', 'conv-a'));
  vi.mocked(api.streamRunEvents).mockImplementation(async (runId) => {
    if (runId === 'run-1') await held;
  });

  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let firstSend!: Promise<void>;
  act(() => {
    firstSend = result.current.send('first reply', 'agent-a', true, [], 'off');
  });
  await waitFor(() => expect(result.current.isSending).toBe(true));
  act(() => {
    result.current.enqueueMessage('keep me for A', 'agent-a', true, [], 'off');
  });
  expect(result.current.pendingMessages).toHaveLength(1);

  act(() => {
    result.current.detachActiveRun();
    result.current.selectConversation('conv-b');
  });
  expect(result.current.pendingMessages).toHaveLength(0);

  await act(async () => {
    release();
    await firstSend;
  });

  act(() => result.current.selectConversation('conv-a'));
  expect(result.current.pendingMessages).toHaveLength(1);
  await act(async () => {
    await result.current.resumeActiveRun('conv-a', 'agent-a');
  });

  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalledTimes(2));
  const secondSend = vi.mocked(api.createMessageRun).mock.calls[1];
  expect(secondSend[0]).toBe('conv-a');
  expect(secondSend[1]).toBe('keep me for A');
  await waitFor(() => expect(result.current.pendingMessages).toHaveLength(0));
});
