import {
  applyContextCompactionUsage,
  appendReasoningDeltaToAssistant,
  appendTextDeltaToAssistant,
  collectPlanModeAnswers,
  findPendingPlanInteraction,
  interruptActiveRun,
  mergeAssistantEvent,
  mergeLoadedAndLiveMessages,
  upsertToolOnMessages,
  toUiMessageItems,
} from './conversationMessages';
import type { ConversationUsage, UiMessage } from '../types';

function assistant(overrides: Partial<UiMessage> = {}): UiMessage {
  return {
    id: 'assistant-1',
    agent_id: 'agent-1',
    conversation_id: 'conversation-1',
    role: 'assistant',
    content: 'model turn',
    status: 'done',
    created_at: '2026-08-15T00:00:00.000Z',
    clientId: 'client-1',
    ...overrides,
  };
}

test('keeps an assistant bubble streaming until the run emits done', () => {
  const next = mergeAssistantEvent(
    [assistant({ content: 'tool round' })],
    assistant({ id: 'assistant-2', content: '' }),
  );

  expect(next).toHaveLength(1);
  expect(next[0]).toMatchObject({ content: 'tool round', status: 'streaming' });
});

test('does not duplicate streamed reasoning when the completed assistant event arrives', () => {
  const next = mergeAssistantEvent(
    [assistant({
      content: 'reply 1',
      reasoning_content: 'thinking 1',
      blocks: [
        { type: 'text', content: 'reply 1' },
        { type: 'reasoning', content: 'thinking 1' },
      ],
    })],
    assistant({ content: 'reply 1', reasoning_content: 'thinking 1' }),
  );

  expect(next[0]).toMatchObject({ reasoning_content: 'thinking 1' });
  expect(next[0].blocks?.map((block) => block.type)).toEqual(['text', 'reasoning']);
});

test('merges the assistant snapshot into its turn when guidance trails it', () => {
  const next = mergeAssistantEvent(
    [
      assistant({ content: 'streamed', status: 'streaming', blocks: [{ type: 'text', content: 'streamed' }] }),
      {
        id: '',
        agent_id: 'agent-1',
        conversation_id: 'conversation-1',
        role: 'user',
        content: '请调整方向',
        status: 'done',
        created_at: '2026-08-15T00:00:01.000Z',
        clientId: 'client-steer',
      },
    ],
    assistant({ id: 'assistant-2', content: 'streamed' }),
  );

  expect(next).toHaveLength(2);
  expect(next[0]).toMatchObject({ id: 'assistant-2', content: 'streamed', status: 'streaming' });
  expect(next[1]).toMatchObject({ role: 'user', id: '', content: '请调整方向' });
});

test('starts a new assistant bubble after guidance has been confirmed by the server', () => {
  const items: UiMessage[] = [
    assistant({ id: 'assistant-1', content: 'before', status: 'done' }),
    {
      id: 'user-2',
      agent_id: 'agent-1',
      conversation_id: 'conversation-1',
      role: 'user',
      content: '请调整方向',
      status: 'done',
      created_at: '2026-08-15T00:00:01.000Z',
      clientId: 'user-2',
    },
  ];

  const next = mergeAssistantEvent(items, assistant({ id: 'assistant-2', content: 'after' }));

  expect(next).toHaveLength(3);
  expect(next[2]).toMatchObject({ id: 'assistant-2', content: 'after' });
});

test('interrupts the assistant turn even when guidance is still pending', () => {
  const next = interruptActiveRun(
    [
      {
        id: 'user-1',
        agent_id: 'agent-1',
        conversation_id: 'conversation-1',
        role: 'user',
        content: 'start',
        status: 'done',
        created_at: '2026-08-15T00:00:00.000Z',
        clientId: 'user-1',
      },
      assistant({ content: 'streaming reply', status: 'streaming' }),
      {
        id: '',
        agent_id: 'agent-1',
        conversation_id: 'conversation-1',
        role: 'user',
        content: 'pending guidance',
        status: 'done',
        created_at: '2026-08-15T00:00:01.000Z',
        clientId: 'client-steer',
      },
    ],
    'stopped',
    'error',
  );

  expect(next[1]).toMatchObject({ content: 'streaming reply', status: 'failed' });
  expect(next[2]).toMatchObject({ role: 'user', id: '', content: 'pending guidance' });
});

test('keeps failed assistant events failed', () => {
  const next = mergeAssistantEvent(
    [assistant()],
    assistant({ id: 'assistant-error', content: 'request failed', status: 'failed' }),
  );

  expect(next[0]).toMatchObject({ content: 'request failed', status: 'failed' });
});

test('keeps one reasoning block directly before the latest streamed reply', () => {
  let current = assistant({ content: 'reply 1', blocks: [{ type: 'text', content: 'reply 1' }] });
  current = appendReasoningDeltaToAssistant(current, 'thinking 1');
  current = appendTextDeltaToAssistant(current, 'reply 2');
  current = appendReasoningDeltaToAssistant(current, 'thinking 2');
  current = appendTextDeltaToAssistant(current, 'reply 3');

  expect(current.blocks?.map((block) => block.type)).toEqual(['text', 'text', 'reasoning', 'text']);
  expect(current.blocks?.[2]).toMatchObject({ type: 'reasoning', content: 'thinking 1thinking 2' });
});

test('rebuilds loop history with one reasoning block before the latest assistant turn', () => {
  const items = toUiMessageItems([
    {
      ...assistant({ id: 'assistant-1', content: 'reply 1', reasoning_content: 'thinking 1' }),
      tool_calls: [{
        id: 'call-1',
        type: 'function',
        function: { name: 'lookup', arguments: '{}' },
      }],
    },
    assistant({ id: 'assistant-2', content: 'reply 2', reasoning_content: 'thinking 2' }),
  ]);

  expect(items).toHaveLength(1);
  expect(items[0].blocks?.map((block) => block.type)).toEqual([
    'text',
    'tool',
    'reasoning',
    'text',
  ]);
});

test('keeps the assistant reply after a persisted compaction marker visible', () => {
  const marker = assistant({
    id: 'compaction-1',
    content: '',
    system_event: {
      type: 'context_compacted',
      source: 'automatic',
      threshold_percent: 90,
      before_tokens: 9700,
      after_tokens: 1300,
      created_at: '2026-08-15T00:01:00.000Z',
    },
  });
  const items = toUiMessageItems([
    assistant({ id: 'assistant-before', content: 'before compaction' }),
    marker,
    assistant({ id: 'assistant-after', content: 'after compaction' }),
  ]);

  expect(items).toHaveLength(3);
  expect(items[1]).toMatchObject({ system_event: marker.system_event, content: '' });
  expect(items[2]).toMatchObject({ content: 'after compaction' });
});

test('starts a new assistant bubble after a live compaction event', () => {
  const marker = assistant({
    id: 'compaction-1',
    content: '',
    system_event: {
      type: 'context_compacted',
      source: 'automatic',
      threshold_percent: 90,
      before_tokens: 9700,
      after_tokens: 1300,
      created_at: '2026-08-15T00:01:00.000Z',
    },
  });
  const items = mergeAssistantEvent([marker], assistant({ id: 'assistant-after', content: 'after compaction' }));

  expect(items).toHaveLength(2);
  expect(items[0]).toMatchObject({ system_event: marker.system_event });
  expect(items[1]).toMatchObject({ content: 'after compaction' });
});

test('does not attach a post-compaction tool call to the separator', () => {
  const marker = assistant({
    id: 'compaction-1',
    content: '',
    system_event: {
      type: 'context_compacted',
      source: 'automatic',
      threshold_percent: 90,
      before_tokens: 9700,
      after_tokens: 1300,
      created_at: '2026-08-15T00:01:00.000Z',
    },
  });
  const items = upsertToolOnMessages(
    [marker],
    {
      call_id: 'call-after-compaction',
      name: 'lookup',
      arguments: {},
      status: 'running',
    },
    'agent-1',
    'conversation-1',
  );

  expect(items).toHaveLength(2);
  expect(items[0]).toMatchObject({ system_event: marker.system_event });
  expect(items[1]).toMatchObject({ role: 'assistant', content: '' });
  expect(items[1]).not.toMatchObject({ system_event: expect.anything() });
  expect(items[1].role === 'assistant' && items[1].blocks?.[0]).toMatchObject({
    type: 'tool',
    tool: { call_id: 'call-after-compaction' },
  });
});

const planQuestions = {
  status: 'questions',
  questions: [{
    id: 'route',
    question: '走哪条？',
    allow_custom: true,
    selection_mode: 'single',
    options: [{ id: 'clip', title: '剪贴板', description: '手动粘贴' }],
  }],
};

function planInteraction(callId: string): UiMessage {
  return assistant({
    id: `assistant-${callId}`,
    blocks: [{
      type: 'tool',
      tool: {
        call_id: callId,
        name: 'plan_mode_interaction',
        arguments: planQuestions,
        status: 'completed',
        result: {
          runtime: 'builtin_plan_mode',
          structured_content: planQuestions,
        },
      },
    }],
  });
}

function userMessage(content: string): UiMessage {
  return assistant({
    id: `user-${content}`,
    role: 'user',
    content,
    blocks: undefined,
  });
}

test('treats the newest plan interaction as pending when no user message follows', () => {
  expect(findPendingPlanInteraction([planInteraction('call-2')])).toEqual(planQuestions);
});

test('ignores answered plan interactions when a newer one is pending', () => {
  const messages = [
    planInteraction('call-1'),
    userMessage('计划问题回答：\n- route: clip'),
    planInteraction('call-2'),
  ];
  expect(findPendingPlanInteraction(messages)).toEqual(planQuestions);
});

test('does not resurrect an answered plan interaction after reload', () => {
  const messages = [
    planInteraction('call-1'),
    userMessage('计划问题回答：\n- route: clip'),
  ];
  expect(findPendingPlanInteraction(messages)).toBeNull();
});

test('maps plan answers to their own interaction call id', () => {
  const messages = [
    planInteraction('call-1'),
    userMessage('计划问题回答：\n- route: clip'),
    planInteraction('call-2'),
  ];
  expect(collectPlanModeAnswers(messages)).toEqual({
    'call-1': '计划问题回答：\n- route: clip',
  });
});

test('uses the compacted token estimate for the context ring', () => {
  const usage: ConversationUsage = {
    input_tokens: 90_000,
    output_tokens: 5_000,
    cache_write_tokens: 0,
    cache_read_tokens: 10_000,
    total_tokens: 105_000,
    cost_usd: 0.12,
  };

  const next = applyContextCompactionUsage(usage, {
    source: 'automatic',
    threshold_percent: 85,
    before_tokens: 105_000,
    after_tokens: 18_000,
    created_at: '2026-11-26T02:00:00Z',
  });

  expect(next.total_tokens).toBe(18_000);
  expect(next.cost_usd).toBe(0.12);
  expect(usage.total_tokens).toBe(105_000);
});

test('keeps different group members in separate history bubbles', () => {
  const rows = toUiMessageItems([
    assistant({ id: 'main', agent_id: 'coordinator', content: 'Delegated work' }),
    assistant({ id: 'member', agent_id: 'specialist', content: 'Task result' }),
    assistant({ id: 'followup', agent_id: 'coordinator', content: 'Summary' }),
  ]);
  expect(rows.map((row) => row.agent_id)).toEqual(['coordinator', 'specialist', 'coordinator']);
  expect(rows.map((row) => row.content)).toEqual(['Delegated work', 'Task result', 'Summary']);
});

test('does not overwrite a member report with the coordinator streaming snapshot', () => {
  const report = assistant({ id: 'report', agent_id: 'member', content: 'Result' });
  const rows = mergeAssistantEvent([report], assistant({ id: 'summary', agent_id: 'coordinator', content: 'Summary' }));
  expect(rows).toHaveLength(2);
  expect(rows[0]).toMatchObject({ agent_id: 'member', content: 'Result' });
  expect(rows[1]).toMatchObject({ agent_id: 'coordinator', content: 'Summary' });
});

test('merges history with messages sent while the history request was loading', () => {
  const started = Date.now();
  const loaded = [
    assistant({ id: 'old-assistant', content: 'older reply' }),
  ];
  const live = [
    assistant({
      id: '',
      agent_id: 'agent-1',
      conversation_id: 'conversation-1',
      role: 'user',
      content: 'new message',
      status: 'done',
      created_at: new Date(started + 10).toISOString(),
      clientId: 'optimistic-user',
    } as UiMessage),
    assistant({
      id: '',
      content: '',
      status: 'streaming',
      created_at: new Date(started + 10).toISOString(),
      clientId: 'optimistic-assistant',
    }),
  ];

  const merged = mergeLoadedAndLiveMessages(loaded, live, started);
  expect(merged.map((message) => message.content)).toEqual(['older reply', 'new message', '']);
  expect(merged[1].role).toBe('user');
});

test('deduplicates an optimistic message that already reached the history snapshot', () => {
  const started = Date.now();
  const persisted = assistant({
    id: 'persisted-user',
    role: 'user',
    content: 'same message',
    status: 'done',
    created_at: new Date(started + 20).toISOString(),
    clientId: 'persisted-user',
  } as UiMessage);
  const optimistic = {
    ...persisted,
    id: '',
    clientId: 'optimistic-user',
    created_at: new Date(started + 15).toISOString(),
  };

  const merged = mergeLoadedAndLiveMessages([persisted], [optimistic], started);
  expect(merged).toHaveLength(1);
  expect(merged[0].id).toBe('persisted-user');
});
