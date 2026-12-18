import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../i18n';
import { useConversations } from './useConversations';
import * as api from '../api';
import type { AgentRun, ChatMessage, Conversation, StreamEvent } from '../types';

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

function historyMessage(id: string, role: 'user' | 'assistant', content: string): ChatMessage {
  return {
    id,
    agent_id: 'agent-a',
    conversation_id: 'conv-a',
    role,
    content,
    status: 'done',
    created_at: '2026-12-01T00:00:00Z',
    attachments: [],
    shortcut_actions: [],
  } as ChatMessage;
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
  vi.mocked(api.cancelMessageRun).mockResolvedValue({ ...runningRun('run-1', 'conv-a'), status: 'cancelled' });
  vi.mocked(api.streamRunEvents).mockResolvedValue(undefined);
});

test('switching conversations while a send is being created does not abort it and replays it when returning', async () => {
  let createSignal: AbortSignal | undefined;
  let releaseCreate!: (run: AgentRun) => void;
  let aborted = false;
  const run = runningRun('run-1', 'conv-a');
  vi.mocked(api.createMessageRun).mockImplementation((...args) => {
    createSignal = args[8];
    return new Promise<AgentRun>((resolve, reject) => {
      createSignal?.addEventListener('abort', () => {
        aborted = true;
        reject(new DOMException('Aborted', 'AbortError'));
      });
      releaseCreate = resolve;
    });
  });
  vi.mocked(api.readActiveConversationRun).mockImplementation(async (conversationId) => (
    conversationId === 'conv-a' ? run : null
  ));
  vi.mocked(api.streamRunEvents).mockImplementation(async (_runId, _after, onEvent) => {
    onEvent({ event: 'user', data: historyMessage('server-user', 'user', 'hello') } as StreamEvent);
    onEvent({ event: 'delta', data: 'reply' } as StreamEvent);
    onEvent({ event: 'done', data: {} } as StreamEvent);
  });

  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let sending!: Promise<void>;
  act(() => {
    sending = result.current.send('hello', 'agent-a', true, [], 'off');
  });
  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalledTimes(1));
  expect(createSignal).toBeUndefined();

  act(() => {
    result.current.detachActiveRun();
    result.current.selectConversation('conv-b');
  });
  expect(aborted).toBe(false);

  // The user comes back before the create-run response arrives.
  act(() => result.current.selectConversation('conv-a'));
  await act(async () => {
    releaseCreate(run);
    await sending;
  });

  await waitFor(() => expect(api.streamRunEvents).toHaveBeenCalledWith('run-1', 0, expect.any(Function), expect.any(AbortSignal)));
  expect(result.current.messages.some((message) => message.role === 'user' && message.content === 'hello')).toBe(true);
  expect(result.current.messages.some((message) => message.role === 'assistant' && message.content === 'reply')).toBe(true);
});

test('a detached send keeps running without streaming into another conversation', async () => {
  let releaseCreate!: (run: AgentRun) => void;
  const run = runningRun('run-1', 'conv-a');
  vi.mocked(api.createMessageRun).mockImplementation(() => new Promise<AgentRun>((resolve) => {
    releaseCreate = resolve;
  }));
  vi.mocked(api.readActiveConversationRun).mockImplementation(async (conversationId) => (
    conversationId === 'conv-a' ? run : null
  ));
  vi.mocked(api.streamRunEvents).mockImplementation(async (_runId, _after, onEvent) => {
    onEvent({ event: 'user', data: historyMessage('server-user', 'user', 'hello') } as StreamEvent);
    onEvent({ event: 'delta', data: 'reply' } as StreamEvent);
    onEvent({ event: 'done', data: {} } as StreamEvent);
  });

  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let sending!: Promise<void>;
  act(() => {
    sending = result.current.send('hello', 'agent-a', true, [], 'off');
  });
  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalledTimes(1));

  act(() => {
    result.current.detachActiveRun();
    result.current.selectConversation('conv-b');
  });
  await act(async () => {
    releaseCreate(run);
    await sending;
  });

  expect(api.streamRunEvents).not.toHaveBeenCalled();
  expect(result.current.messages).toHaveLength(0);
  expect(result.current.runningConversationIds.has('conv-a')).toBe(true);

  act(() => result.current.selectConversation('conv-a'));
  await act(async () => {
    await result.current.resumeActiveRun('conv-a', 'agent-a');
  });
  expect(result.current.messages.some((message) => message.role === 'user' && message.content === 'hello')).toBe(true);
  expect(result.current.messages.some((message) => message.role === 'assistant' && message.content === 'reply')).toBe(true);
});

test('a late history load does not overwrite a message sent while it was loading', async () => {
  let resolveHistory!: (page: { messages: ChatMessage[]; has_more: boolean; usage: typeof usage }) => void;
  vi.mocked(api.readConversationMessages).mockImplementationOnce(() => new Promise((resolve) => {
    resolveHistory = resolve;
  }));
  const run = runningRun('run-1', 'conv-a');
  vi.mocked(api.createMessageRun).mockResolvedValue(run);
  let releaseStream!: () => void;
  vi.mocked(api.streamRunEvents).mockImplementation(async (_runId, _after, onEvent) => {
    onEvent({ event: 'user', data: historyMessage('server-user', 'user', 'hello') } as StreamEvent);
    await new Promise<void>((resolve) => { releaseStream = resolve; });
    onEvent({ event: 'delta', data: 'reply' } as StreamEvent);
    onEvent({ event: 'done', data: {} } as StreamEvent);
  });

  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let loading!: Promise<boolean>;
  act(() => {
    loading = result.current.loadMessages('conv-a');
  });
  await waitFor(() => expect(result.current.isLoadingChat).toBe(true));

  let sending!: Promise<void>;
  act(() => {
    sending = result.current.send('hello', 'agent-a', true, [], 'off');
  });
  await waitFor(() => expect(result.current.messages.some((message) => (
    message.role === 'user' && message.id === 'server-user'
  ))).toBe(true));

  await act(async () => {
    resolveHistory({
      messages: [historyMessage('old-user', 'user', 'older message')],
      has_more: false,
      usage,
    });
    await loading;
  });

  expect(result.current.isLoadingChat).toBe(false);
  expect(result.current.messages.some((message) => message.content === 'older message')).toBe(true);
  expect(result.current.messages.some((message) => message.role === 'user' && message.content === 'hello')).toBe(true);
  expect(result.current.messages.some((message) => message.role === 'assistant' && message.status === 'streaming')).toBe(true);

  await act(async () => {
    releaseStream();
    await sending;
  });
  expect(result.current.messages.some((message) => message.role === 'user' && message.content === 'hello')).toBe(true);
  expect(result.current.messages.some((message) => message.role === 'assistant' && message.content === 'reply')).toBe(true);
});

test('cancelling while create-run is pending cancels the run once its id is available', async () => {
  let releaseCreate!: (run: AgentRun) => void;
  const run = runningRun('run-1', 'conv-a');
  vi.mocked(api.createMessageRun).mockImplementation(() => new Promise<AgentRun>((resolve) => {
    releaseCreate = resolve;
  }));

  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let sending!: Promise<void>;
  act(() => {
    sending = result.current.send('hello', 'agent-a', true, [], 'off');
  });
  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalledTimes(1));

  act(() => result.current.cancelActiveSend());
  await act(async () => {
    releaseCreate(run);
    await sending;
  });

  await waitFor(() => expect(api.cancelMessageRun).toHaveBeenCalledWith('run-1'));
  expect(api.streamRunEvents).not.toHaveBeenCalled();
});
