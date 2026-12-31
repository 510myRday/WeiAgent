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

test('selection, running badges and activity share one read per scope during startup', async () => {
  const { result } = renderConversations();
  vi.mocked(api.listActiveAgentRuns).mockResolvedValue([runningRun('r', 'conv-b')]);
  await act(async () => {
    const load = result.current.loadConversationsForAgent('agent-a');
    const snapshot = await result.current.refreshUnreadState(['agent-a', 'agent-a']);
    await load;
    expect(snapshot?.get('agent-a')).toEqual([conversationA, conversationB]);
  });
  expect(api.listConversations).toHaveBeenCalledOnce();
  expect(api.listActiveAgentRuns).toHaveBeenCalledOnce();
  expect(result.current.runningConversationIds.has('conv-b')).toBe(true);
});

test('failed run lookup cannot mark a conversation as finished', async () => {
  const { result } = renderConversations();
  const poll = () => act(async () => { await result.current.refreshUnreadState(['agent-a'], true); });
  vi.mocked(api.listActiveAgentRuns).mockResolvedValueOnce([runningRun('r', 'conv-b')]);
  await poll();
  vi.mocked(api.listActiveAgentRuns).mockRejectedValueOnce(new Error('offline'));
  await poll();
  expect(result.current.runningConversationIds.has('conv-b')).toBe(true);
  expect(result.current.unreadConversationIdsByAgent).toEqual({});
  await poll();
  expect(result.current.unreadConversationIdsByAgent).toEqual({ 'agent-a': ['conv-b'] });
});

test('a slow badge poll cannot replace a newer selection load', async () => {
  const { result } = renderConversations();
  let resolve!: (value: Conversation[]) => void;
  vi.mocked(api.listConversations).mockReturnValueOnce(new Promise((done) => { resolve = done; }));
  await act(async () => {
    const stale = result.current.refreshUnreadState(['agent-a']);
    await result.current.loadConversationsForAgent('agent-a');
    resolve([]);
    expect(await stale).toBeUndefined();
  });
  expect(result.current.conversations).toHaveLength(2);
});

test('partial startup does not discard unread baselines for groups', async () => {
  localStorage.setItem('weiagent:chat-conversation-snapshots:v1', JSON.stringify({ 'conv-a': 0 }));
  const { result } = renderConversations();
  await act(async () => {
    await result.current.refreshUnreadState([], false);
    await result.current.refreshUnreadState(['group:team']);
  });
  expect(result.current.unreadConversationIdsByAgent).toEqual({ 'group:team': ['conv-a'] });
});

test('new history releases the pagination spinner and ignores a stale page', async () => {
  const { result } = renderConversations();
  vi.mocked(api.readConversationMessages).mockResolvedValueOnce({ messages: [], next_cursor: 'older', has_more: true });
  await act(async () => { await result.current.loadMessages('conv-a'); });
  let release!: () => void;
  vi.mocked(api.readConversationMessages).mockImplementationOnce(async () => {
    await new Promise<void>((done) => { release = done; });
    return { messages: [historyMessage('old', 'user', 'old')], has_more: false };
  });
  let page!: Promise<boolean>;
  act(() => { page = result.current.loadOlderMessages('conv-a'); });
  expect(result.current.isLoadingOlderMessages).toBe(true);
  await act(async () => { await result.current.loadMessages('conv-a', true); });
  expect(result.current.isLoadingOlderMessages).toBe(false);
  await act(async () => {
    release();
    expect(await page).toBe(false);
  });
  expect(result.current.messages).toEqual([]);
});

test('finishing a deletion cannot clear a newly selected transcript', async () => {
  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let release!: () => void;
  vi.mocked(api.deleteConversation).mockReturnValueOnce(new Promise<void>((done) => { release = done; }));
  vi.mocked(api.listConversations).mockResolvedValueOnce([conversationB]);
  const deletion = result.current.removeConversation('conv-a', 'agent-a');
  act(() => result.current.selectConversation('conv-b'));
  const message = { ...historyMessage('b', 'user', 'keep'), conversation_id: 'conv-b' };
  vi.mocked(api.readConversationMessages).mockResolvedValueOnce({ messages: [message], has_more: false });
  await act(async () => { await result.current.loadMessages('conv-b'); });
  await act(async () => { release(); await deletion; });
  expect(result.current.activeConversationId).toBe('conv-b');
  expect(result.current.messages[0]?.content).toBe('keep');
});

test('late creation does not move selection back from another conversation', async () => {
  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let release!: (value: Conversation) => void;
  vi.mocked(api.createConversation).mockReturnValueOnce(new Promise((done) => { release = done; }));
  const creation = result.current.createNewConversation('agent-a');
  act(() => result.current.selectConversation('conv-b'));
  await act(async () => { release({ ...conversationA, id: 'new' }); await creation; });
  expect(result.current.activeConversationId).toBe('conv-b');
  expect(result.current.conversations[0]?.id).toBe('new');
});

test('idle polls skip unchanged lists and retry partial failures without losing unread baselines', async () => {
  const { result } = renderConversations();
  vi.mocked(api.listConversations).mockImplementation(async (id) => id === 'agent-a' ? [conversationA] : [conversationB]);
  const poll = (revision: string) => act(async () => {
    await result.current.refreshUnreadState(['agent-a', 'agent-b'], true, undefined, {
      'agent-a': revision, 'agent-b': 'stable',
    });
  });
  await poll('first');
  await poll('first');
  expect(api.listConversations).toHaveBeenCalledTimes(2);
  expect(api.listActiveAgentRuns).toHaveBeenCalledTimes(2);
  vi.mocked(api.listActiveAgentRuns).mockRejectedValueOnce(new Error('offline'));
  await poll('second');
  await poll('second');
  await poll('second');
  expect(api.listConversations).toHaveBeenCalledTimes(4);
  expect(api.listActiveAgentRuns).toHaveBeenCalledTimes(4);
  expect(JSON.parse(localStorage.getItem('weiagent:chat-conversation-snapshots:v1')!)).toEqual({
    'conv-a': 1, 'conv-b': 1,
  });
});

test('a silent group refresh preserves expanded pages and their oldest cursor', async () => {
  const { result } = renderConversations();
  const user = (id: string) => historyMessage(id, 'user', id);
  vi.mocked(api.readConversationMessages)
    .mockResolvedValueOnce({ messages: [user('recent')], has_more: true, next_cursor: 'recent' })
    .mockResolvedValueOnce({ messages: [user('old')], has_more: true, next_cursor: 'old' })
    .mockResolvedValueOnce({ messages: [user('recent'), user('new')], has_more: true, next_cursor: 'recent' })
    .mockResolvedValueOnce({ messages: [user('first')], has_more: false });
  await act(async () => { await result.current.loadMessages('conv-a'); });
  await act(async () => { await result.current.loadOlderMessages('conv-a'); });
  await act(async () => { await result.current.loadMessages('conv-a', true); });
  await act(async () => { await result.current.loadOlderMessages('conv-a'); });
  expect(api.readConversationMessages).toHaveBeenLastCalledWith('conv-a', 'old');
  expect(result.current.messages.map((item) => item.id)).toEqual(['first', 'old', 'recent', 'new']);
  expect(result.current.hasOlderMessages).toBe(false);
});

test('switching away between idle polls preserves the unread baseline', async () => {
  const { result } = renderConversations();
  const poll = (revision: string) => act(async () => {
    await result.current.refreshUnreadState(['agent-a'], true, undefined, { 'agent-a': revision });
  });
  await poll('first');
  act(() => result.current.selectConversation('conv-a'));
  act(() => result.current.selectConversation('conv-b'));
  await poll('first');
  vi.mocked(api.listConversations).mockResolvedValueOnce([{ ...conversationA, message_count: 2 }, conversationB]);
  await poll('second');
  expect(result.current.unreadConversationIdsByAgent).toEqual({ 'agent-a': ['conv-a'] });
});

test('a selected conversation stays unread while its transcript is hidden, including when a run finishes', async () => {
  const { result, rerender } = renderHook(({ visible }) => useConversations({
    activeAgentId: 'agent-a', transcriptVisible: visible,
    newConversationTitle: 'New conversation', imageOnlyConversationTitle: 'Image',
    imageAttachmentTitleNote: 'Image attached', runCancelledMessage: 'Cancelled', runInterruptedMessage: 'Interrupted',
  }), { wrapper: I18nProvider, initialProps: { visible: true } });
  await act(async () => { await result.current.loadConversationsForAgent('agent-a'); });
  act(() => result.current.selectConversation('conv-a'));
  rerender({ visible: false });
  vi.mocked(api.listActiveAgentRuns).mockResolvedValueOnce([runningRun('r', 'conv-a')]);
  await act(async () => { await result.current.refreshUnreadState(['agent-a']); });
  expect(result.current.unreadConversationIdsByAgent).toEqual({});
  await act(async () => { await result.current.loadConversationsForAgent('agent-a'); });
  expect(result.current.unreadConversationIdsByAgent).toEqual({ 'agent-a': ['conv-a'] });
  await act(async () => { await result.current.refreshUnreadState(['agent-a']); });
  expect(result.current.unreadConversationIdsByAgent).toEqual({ 'agent-a': ['conv-a'] });
  rerender({ visible: true });
  expect(result.current.unreadConversationIdsByAgent).toEqual({});
});

test('counts new conversations with replies between polls without flagging older history or empty chats', async () => {
  const { result } = renderConversations();
  const poll = (revision: string) => act(async () => {
    await result.current.refreshUnreadState(['agent-a'], true, undefined, { 'agent-a': revision });
  });
  await poll('1');
  expect(result.current.unreadConversationIdsByAgent).toEqual({});
  vi.mocked(api.listConversations).mockResolvedValueOnce([
    conversationA, conversationB, { ...conversationA, id: 'new', message_count: 2 },
    { ...conversationB, id: 'empty', message_count: 0 },
  ]);
  await poll('2');
  expect(result.current.unreadConversationIdsByAgent).toEqual({ 'agent-a': ['new'] });
});

test('live context estimates, compaction and actual usage win over late history and old events', async () => {
  let resolveHistory!: (page: { messages: ChatMessage[]; has_more: boolean; usage: typeof usage }) => void;
  vi.mocked(api.readConversationMessages).mockImplementationOnce(() => new Promise((resolve) => {
    resolveHistory = resolve;
  }));
  vi.mocked(api.createMessageRun).mockResolvedValue(runningRun('run-1', 'conv-a'));
  let push!: (event: StreamEvent) => void;
  let finish!: () => void;
  vi.mocked(api.streamRunEvents).mockImplementation(async (_id, _after, onEvent) => {
    push = onEvent;
    await new Promise<void>((resolve) => { finish = resolve; });
  });
  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let loading!: Promise<boolean>;
  act(() => { loading = result.current.loadMessages('conv-a'); });
  let sending!: Promise<void>;
  act(() => { sending = result.current.send('continue', 'agent-a', true, [], 'off'); });
  await waitFor(() => expect(push).toBeDefined());
  const estimate: StreamEvent = {
    event: 'context_usage', sequence: 2,
    data: { total_tokens: 134020, context_size: 272000, estimated: true },
  };
  act(() => push(estimate));
  await act(async () => {
    resolveHistory({ messages: [], has_more: false, usage });
    await loading;
  });
  expect(result.current.conversationUsage).toMatchObject(estimate.data);
  act(() => push({
    event: 'context_compacted', sequence: 3,
    data: { source: 'automatic', threshold_percent: 85, before_tokens: 134020, after_tokens: 12300, created_at: '2026-12-31T00:02:00Z' },
  }));
  expect(result.current.conversationUsage).toMatchObject({ total_tokens: 12300, estimated: true });
  act(() => push({
    event: 'usage', sequence: 4,
    data: { ...usage, provider_id: 'provider', model_id: 'model', total_prompt_tokens: 12500, cache_read_tokens: 12000, input_tokens: 500, output_tokens: 33, total_tokens: 12533 },
  }));
  act(() => push(estimate));
  expect(result.current.conversationUsage).toMatchObject({ total_tokens: 12533, estimated: false });
  await act(async () => { finish(); await sending; });
  expect(result.current.conversationUsage.total_tokens).toBe(12533);
});

test('switching conversations ignores a late context update from the detached stream', async () => {
  vi.mocked(api.createMessageRun).mockResolvedValue(runningRun('run-1', 'conv-a'));
  let push!: (event: StreamEvent) => void;
  let finish!: () => void;
  vi.mocked(api.streamRunEvents).mockImplementation(async (_id, _after, onEvent) => {
    push = onEvent;
    await new Promise<void>((resolve) => { finish = resolve; });
  });
  const { result } = renderConversations();
  act(() => result.current.selectConversation('conv-a'));
  let sending!: Promise<void>;
  act(() => { sending = result.current.send('start', 'agent-a', true, [], 'off'); });
  await waitFor(() => expect(push).toBeDefined());
  act(() => result.current.selectConversation('conv-b'));
  vi.mocked(api.readConversationMessages).mockResolvedValueOnce({ messages: [], has_more: false, usage: { ...usage, total_tokens: 456 } });
  await act(async () => { await result.current.loadMessages('conv-b'); });
  await act(async () => {
    push({ event: 'context_usage', data: { total_tokens: 220000, context_size: 272000, estimated: true } });
    finish();
    await sending;
  });
  expect(result.current.conversationUsage.total_tokens).toBe(456);
});
