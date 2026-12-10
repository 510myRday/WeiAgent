import { act, renderHook, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../i18n';
import { useConversations } from './useConversations';
import * as api from '../api';
import { writePersistedConversationId } from '../utils/navigationState';
import type { StreamEvent } from '../types';

const control = vi.hoisted(() => ({ calls: 0, release: null as (() => void) | null, holdFirst: true, events: [] as StreamEvent[] }));
vi.mock('../api', async (original) => ({
  ...await original<typeof import('../api')>(),
  listConversations: vi.fn(async () => [{ id: 'conversation', agent_id: 'coordinator', title: 'Topic', message_count: 1, is_pinned: false, created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z' }]),
  listActiveAgentRuns: vi.fn(async () => []),
  readActiveConversationRun: vi.fn(async () => ({ id: 'automatic-coordinator-run', agent_id: 'coordinator', conversation_id: 'conversation', status: 'running', latest_sequence: 0, created_at: '2026-12-03T00:00:00Z' })),
  readConversationMessages: vi.fn(async () => ({ messages: [], has_more: false })),
  readConversationUsage: vi.fn(async () => ({ input_tokens: 0, output_tokens: 0, cache_write_tokens: 0, cache_read_tokens: 0, total_tokens: 0, cost_usd: 0 })),
  generateConversationTitle: vi.fn(async () => ({ id: 'conversation', title: 'Topic' })),
  createMessageRun: vi.fn(async () => ({ id: 'queued-user-run', agent_id: 'member', conversation_id: 'conversation', status: 'running', latest_sequence: 0, created_at: '2026-12-03T00:00:00Z' })),
  streamRunEvents: vi.fn(async (_runId, _after, onEvent) => {
    const call = control.calls;
    control.calls += 1;
    for (const event of control.events) onEvent(event);
    if (call === 0 && control.holdFirst) {
      await new Promise<void>((resolve) => { control.release = resolve; });
    }
  }),
}));

beforeEach(() => {
  localStorage.clear();
  control.calls = 0;
  control.release = null;
  control.holdFirst = true;
  control.events = [];
});

test('drains queued user messages after an automatically resumed coordinator run and preserves mention routing', async () => {
  localStorage.clear();
  const { result } = renderHook(() => useConversations({ activeAgentId: 'group:team', newConversationTitle: 'New conversation', imageOnlyConversationTitle: 'Image', imageAttachmentTitleNote: 'Image attached', runCancelledMessage: 'Cancelled', runInterruptedMessage: 'Interrupted' }), { wrapper: I18nProvider });
  act(() => result.current.selectConversation('conversation'));
  let running: Promise<void> | undefined;
  act(() => { running = result.current.resumeActiveRun('conversation', 'group:team'); });
  await waitFor(() => expect(result.current.isSending).toBe(true));
  act(() => result.current.enqueueMessage('Direct question', 'group:team', true, [], 'off', 'chat', [], false, ['member-stable-id']));
  expect(result.current.pendingMessages).toHaveLength(1);
  await act(async () => { control.release?.(); await running; });
  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalledOnce());
  const call = vi.mocked(api.createMessageRun).mock.calls[0];
  expect(call[0]).toBe('conversation');
  expect(call[1]).toBe('Direct question');
  expect(call[10]).toEqual(['member-stable-id']);
  await waitFor(() => expect(result.current.pendingMessages).toHaveLength(0));
});

test('removes the empty group streaming placeholder when the user event is replayed', async () => {
  localStorage.clear();
  control.calls = 0;
  control.release = null;
  control.holdFirst = true;
  control.events = [{
    event: 'user',
    data: {
      id: 'user-from-wechat',
      agent_id: 'coordinator',
      conversation_id: 'conversation',
      role: 'user',
      content: '最新有没小一点的，细一点的ai信息',
      status: 'done',
      created_at: '2026-12-03T00:00:00Z',
    },
  }];

  const { result } = renderHook(() => useConversations({ activeAgentId: 'group:team', newConversationTitle: 'New conversation', imageOnlyConversationTitle: 'Image', imageAttachmentTitleNote: 'Image attached', runCancelledMessage: 'Cancelled', runInterruptedMessage: 'Interrupted' }), { wrapper: I18nProvider });
  act(() => result.current.selectConversation('conversation'));
  let running: Promise<void> | undefined;
  act(() => { running = result.current.resumeActiveRun('conversation', 'group:team'); });

  await waitFor(() => expect(result.current.messages.some((message) => message.role === 'user')).toBe(true));
  expect(result.current.messages).toHaveLength(1);
  expect(result.current.messages[0]).toMatchObject({
    role: 'user',
    id: 'user-from-wechat',
    content: '最新有没小一点的，细一点的ai信息',
  });

  await act(async () => { control.release?.(); await running; });
});


test('restores the conversation selected for this scope on reload', async () => {
  localStorage.clear();
  const newer = { id: 'newer-topic', agent_id: 'member', title: 'Newer topic', message_count: 1, is_pinned: false, created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T02:00:00Z' };
  const persisted = { id: 'persisted-topic', agent_id: 'member', title: 'Persisted topic', message_count: 1, is_pinned: false, created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T01:00:00Z' };
  vi.mocked(api.listConversations).mockResolvedValueOnce([newer, persisted]);
  writePersistedConversationId('member', 'persisted-topic');

  const { result } = renderHook(() => useConversations({ activeAgentId: 'member', newConversationTitle: 'New conversation', imageOnlyConversationTitle: 'Image', imageAttachmentTitleNote: 'Image attached', runCancelledMessage: 'Cancelled', runInterruptedMessage: 'Interrupted' }), { wrapper: I18nProvider });
  await act(async () => { await result.current.loadConversationsForAgent('member'); });

  expect(result.current.activeConversationId).toBe('persisted-topic');
});


test('keeps the conversation list reference stable when unread refresh data is unchanged', async () => {
  localStorage.clear();
  const conversation = { id: 'stable-topic', agent_id: 'member', title: 'Stable topic', message_count: 1, is_pinned: false, created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T01:00:00Z' };
  vi.mocked(api.listConversations).mockResolvedValue([conversation]);

  const { result } = renderHook(() => useConversations({ activeAgentId: 'member', newConversationTitle: 'New conversation', imageOnlyConversationTitle: 'Image', imageAttachmentTitleNote: 'Image attached', runCancelledMessage: 'Cancelled', runInterruptedMessage: 'Interrupted' }), { wrapper: I18nProvider });
  await act(async () => { await result.current.loadConversationsForAgent('member'); });
  const loaded = result.current.conversations;

  await act(async () => { await result.current.refreshUnreadState(['member']); });

  expect(result.current.conversations).toBe(loaded);
});

test('retries an unsaved user bubble without duplicating it or sending its client ID to the server', async () => {
  localStorage.clear();
  vi.mocked(api.createMessageRun).mockClear();
  vi.mocked(api.createMessageRun)
    .mockRejectedValueOnce(new Error('Connection failed'))
    .mockRejectedValueOnce(new Error('Still offline'));
  const { result } = renderHook(() => useConversations({ activeAgentId: 'member', newConversationTitle: 'New conversation', imageOnlyConversationTitle: 'Image', imageAttachmentTitleNote: 'Image attached', runCancelledMessage: 'Cancelled', runInterruptedMessage: 'Interrupted' }), { wrapper: I18nProvider });
  act(() => result.current.selectConversation('conversation'));

  await act(async () => { await result.current.send('Try again', 'member', true, [], 'off'); });
  const original = result.current.messages.find((message) => message.role === 'user');
  expect(original?.id).toBe('');
  expect(original?.clientId).toBeTruthy();

  await act(async () => {
    await result.current.send('Try again', 'member', true, [], 'off', 'chat', original!.clientId);
  });
  const users = result.current.messages.filter((message) => message.role === 'user');
  expect(users).toHaveLength(1);
  expect(users[0].content).toBe('Try again');
  expect(users[0].clientId).not.toBe(original?.clientId);
  expect(api.createMessageRun).toHaveBeenCalledTimes(2);
  expect(vi.mocked(api.createMessageRun).mock.calls[1][6]).toBeUndefined();
});
