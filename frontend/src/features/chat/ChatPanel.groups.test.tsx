import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import type { Agent, AppSettings, GroupDispatch, ModelProvider } from '../../types';
import * as api from '../../api';
import { ChatPanel } from './ChatPanel';
import { Sidebar } from '../../components/layout';
import type { ComponentProps } from 'react';
import { writePersistedActiveGroupId, writePersistedConversationId } from '../../utils/navigationState';

const fixtures = vi.hoisted(() => ({
  group: { id: 'team', name: 'Product team', coordinator_agent_id: 'main', member_ids: ['member'], created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z' },
  conversations: [
    { id: 'topic-a', agent_id: 'main', title: 'First topic', message_count: 1, is_pinned: false, created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z' },
    { id: 'topic-b', agent_id: 'main', title: 'Second topic', message_count: 1, is_pinned: false, created_at: '2026-12-03T00:00:00Z', updated_at: '2026-12-03T00:00:00Z' },
  ],
}));
vi.mock('../../api', async (original) => ({
  ...await original<typeof import('../../api')>(),
  listGroups: vi.fn(async () => [fixtures.group]),
  listChannels: vi.fn(async () => []),
  listConversations: vi.fn(async (scope: string) => scope === 'group:team' ? fixtures.conversations : []),
  listActiveAgentRuns: vi.fn(async () => []),
  createConversation: vi.fn(async () => ({ ...fixtures.conversations[0], id: 'new-topic', title: 'New conversation', message_count: 0 })),
  readConversationMessages: vi.fn(async () => ({ messages: [], has_more: false })),
  readActiveConversationRun: vi.fn(async () => null),
  readConversationRevisions: vi.fn(async () => ({})),
  readGroupSync: vi.fn(async () => ({ ...fixtures.conversations[0], revision: '1', run: null })),
  readGroupTasks: vi.fn(async () => []),
  readTaskPlans: vi.fn(async () => []),
  readAgentMcpConfig: vi.fn(async () => { throw new Error('No MCP fixture'); }),
  readAgentSkillsConfig: vi.fn(async () => { throw new Error('No skill fixture'); }),
  readAgentToolsConfig: vi.fn(async () => { throw new Error('No tools fixture'); }),
  createMessageRun: vi.fn(async () => { throw new Error('Stop after capturing the request'); }),
}));

const agents: Agent[] = [
  { id: 'main', name: 'Coordinator', description: '', is_builtin: true, avatar_icon: 'crown', avatar_color: '#2563eb', model_provider_id: '', model_id: '', created_at: '', updated_at: '' },
  { id: 'member', name: 'Specialist', description: '', is_builtin: false, avatar_icon: 'bot', avatar_color: '#22c55e', model_provider_id: '', model_id: '', created_at: '', updated_at: '' },
];
const settings: AppSettings = { host: '127.0.0.1', port: 18283, log_level: 'info', avatar_icon: 'bot', avatar_color: '#22c55e', language: 'en', request_timeout_seconds: 30, request_retry_attempts: 1, context_compress_threshold_percent: 80, goal_loop_iterations: 10000, llm_log_enabled: false, conversation_title_provider_id: null, conversation_title_model_id: null };

function panel(overrides: Partial<ComponentProps<typeof ChatPanel>> = {}) {
  return <I18nProvider><FeedbackProvider><ChatPanel agents={agents} providers={[]} activeAgentId="" isVisible onAgentChange={vi.fn()} onAgentEdit={vi.fn()} onOpenAgentSettings={vi.fn()} onOpenMain={vi.fn()} onBackToList={vi.fn()} onCreateAgent={vi.fn()} settings={settings} latestConversationUpdatedAtByAgent={{}} onAgentActivity={vi.fn()} onUnreadCountChange={vi.fn()} {...overrides} /></FeedbackProvider></I18nProvider>;
}

test('keeps the original chat list limited to agents without a create-group button', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  render(panel());
  await waitFor(() => expect(api.listGroups).toHaveBeenCalled());
  expect(screen.getByRole('button', { name: /Specialist/ })).toBeVisible();
  expect(screen.queryByRole('button', { name: 'Create group' })).not.toBeInTheDocument();
  expect(screen.queryByRole('button', { name: /Product team/ })).not.toBeInTheDocument();
});

test('shows the active WeChat queue in the shared queued-message UI', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  vi.mocked(api.listChannels).mockResolvedValue([{
    id: 'channel-1', kind: 'weixin', name: 'WeChat', group_id: 'team', conversation_id: 'topic-a',
    enabled: true, status: 'connected', last_error: null, connected: true, binding_valid: true,
    group_name: 'Product team', conversation_title: 'First topic', pending_messages: 0, failed_messages: 0,
    inbound_queue: { total: 1, items: [{ key: 'queued-1', conversation_id: 'topic-a', preview: '处理这条微信消息', attachment_count: 2 }] },
    qr_content: null, login_status: 'connected', login_expires_at: null, binding_mode: 'self', auth_url: null,
    auth_status: null, verify_pin: false, last_received_at: null, last_sent_at: null,
  }]);
  render(panel({ mode: 'groups' }));

  fireEvent.click(await screen.findByRole('button', { name: /Product team/ }));
  fireEvent.click(await screen.findByRole('button', { name: /First topic/ }));
  expect(await screen.findByLabelText('Queued messages')).toBeVisible();
  expect(screen.getByText('处理这条微信消息')).toBeVisible();
  expect(screen.getByLabelText('2 attachments')).toBeVisible();
});

test('uses the same muted avatar and hint layout when no group is selected', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const { container } = render(panel({ mode: 'groups', activeAgentId: '' }));
  await waitFor(() => expect(api.listGroups).toHaveBeenCalled());
  await waitFor(() => expect(container.querySelector('.empty-state')).not.toBeNull());

  expect(container.querySelector('.chat-main-identity .chat-avatar')).toHaveClass('avatar-muted');
  expect(container.querySelector('.empty-state-no-agent-hint')).toBeInTheDocument();
  expect(container.querySelector('.empty-state-no-agent-hint svg')).toBeInTheDocument();
});

test('opens groups and multiple group histories exclusively in the group section', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const onAgentChange = vi.fn();
  const { rerender } = render(panel({ mode: 'groups', activeAgentId: 'member', onAgentChange }));
  const group = await screen.findByRole('button', { name: /Product team/ });
  expect(screen.getAllByRole('button', { name: 'Create group' })[0]).toBeVisible();
  expect(screen.queryByRole('button', { name: /Specialist/ })).not.toBeInTheDocument();
  fireEvent.click(group);
  await waitFor(() => expect(api.listConversations).toHaveBeenCalledWith('group:team'));
  expect(await screen.findByRole('button', { name: /First topic/ })).toBeVisible();
  expect(screen.getByRole('button', { name: /Second topic/ })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: /Second topic/ }));
  await waitFor(() => expect(api.readConversationMessages).toHaveBeenCalledWith('topic-b', undefined, expect.any(Number)));
  fireEvent.click(screen.getByRole('button', { name: 'New conversation' }));
  await waitFor(() => expect(api.createConversation).toHaveBeenCalledWith('group:team', expect.any(Object)));
  expect(screen.getByRole('button', { name: 'Group settings' })).toBeVisible();
  expect(onAgentChange).not.toHaveBeenCalled();

  rerender(panel({ mode: 'agents', activeAgentId: 'member', onAgentChange }));
  await waitFor(() => expect(api.listConversations).toHaveBeenCalledWith('member'));
  expect(screen.queryByRole('button', { name: 'Group settings' })).not.toBeInTheDocument();
  expect(screen.queryByRole('button', { name: 'Create group' })).not.toBeInTheDocument();
  rerender(panel({ mode: 'groups', activeAgentId: 'member', onAgentChange }));
  expect(await screen.findByRole('button', { name: 'Group settings' })).toBeVisible();
  expect(onAgentChange).not.toHaveBeenCalled();
});

test('does not carry a group transcript into an agent chat after switching modes', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const onAgentChange = vi.fn();
  const { rerender } = render(panel({ mode: 'groups', activeAgentId: 'member', onAgentChange }));

  fireEvent.click(await screen.findByRole('button', { name: /Product team/ }));
  fireEvent.click(await screen.findByRole('button', { name: /First topic/ }));
  await waitFor(() => expect(api.readConversationMessages).toHaveBeenCalledWith(
    'topic-a',
    undefined,
    expect.any(Number),
  ));

  vi.mocked(api.readConversationMessages).mockClear();
  rerender(panel({ mode: 'agents', activeAgentId: 'member', onAgentChange }));

  await waitFor(() => expect(api.listConversations).toHaveBeenCalledWith('member'));
  await new Promise((resolve) => setTimeout(resolve, 20));
  expect(api.readConversationMessages).not.toHaveBeenCalled();
  expect(onAgentChange).not.toHaveBeenCalled();
});

test('groups everyday work before capability management', () => {
  localStorage.setItem('weiagent-locale', 'en');
  const navigate = vi.fn();
  const { container } = render(<I18nProvider><FeedbackProvider><Sidebar activeNav="groups" groupUnreadCount={2} settings={settings} onNavChange={navigate} onSettingsSave={vi.fn()} /></FeedbackProvider></I18nProvider>);
  expect([...container.querySelectorAll('nav button')].slice(0, 9).map((button) => button.getAttribute('aria-label'))).toEqual(['Direct', 'Groups', 'Memos', 'Tasks', 'Agents', 'Tools', 'Skills', 'Monitor', 'Settings']);
  const direct = screen.getByRole('button', { name: 'Direct' });
  expect(direct).not.toHaveAttribute('aria-current');
  fireEvent.click(direct);
  expect(navigate).toHaveBeenCalledWith('chat');
  const group = screen.getByRole('button', { name: 'Groups' });
  expect(group).toHaveAttribute('aria-current', 'page');
  expect(within(group).getByText('2')).toBeVisible();
  fireEvent.click(group);
  expect(navigate).toHaveBeenCalledWith('groups');
});

test('direct and group badges count, cap and clear independently', () => {
  localStorage.setItem('weiagent-locale', 'en');
  const sidebar = (chat: number, groups: number) => (
    <I18nProvider><FeedbackProvider>
      <Sidebar activeNav="tasks" chatUnreadCount={chat} groupUnreadCount={groups}
        settings={settings} onNavChange={vi.fn()} onSettingsSave={vi.fn()} />
    </FeedbackProvider></I18nProvider>
  );
  const { rerender } = render(sidebar(2, 3));
  const direct = screen.getByRole('button', { name: 'Direct' });
  const groups = screen.getByRole('button', { name: 'Groups' });
  expect(within(direct).getByText('2')).toBeVisible();
  expect(within(groups).getByText('3')).toBeVisible();
  rerender(sidebar(102, 0));
  expect(within(direct).getByText('99+')).toHaveAttribute('title', '102 unread conversations');
  expect(direct).toHaveAttribute('aria-description', '102 unread conversations');
  expect(groups).toHaveTextContent(/^Groups$/);
  expect(groups).not.toHaveAttribute('aria-description');
  rerender(sidebar(0, 3));
  expect(direct).toHaveTextContent(/^Direct$/);
  expect(direct).not.toHaveAttribute('aria-description');
  expect(within(groups).getByText('3')).toBeVisible();
});

test('quick navigation mirrors the rail and keeps chat and task views searchable', async () => {
  localStorage.setItem('weiagent-locale', 'zh');
  const navigate = vi.fn();
  render(<I18nProvider><FeedbackProvider><Sidebar activeNav="groups" settings={settings} onNavChange={navigate} onSettingsSave={vi.fn()} /></FeedbackProvider></I18nProvider>);
  const open = screen.getByRole('button', { name: '快速前往' });
  fireEvent.click(open);
  const dialog = await screen.findByRole('dialog');
  expect([...dialog.querySelectorAll('.jump-list button')].map(button => button.textContent))
    .toEqual(['单聊', '群聊', '备忘录', '任务', '智能体', '工具', '技能', '监控', '设置']);
  fireEvent.change(within(dialog).getByRole('searchbox'), { target: { value: '会话' } });
  expect([...dialog.querySelectorAll('.jump-list button')].map(button => button.textContent)).toEqual(['单聊', '群聊']);
  const groups = within(dialog).getByRole('button', { name: '群聊' });
  expect(groups).toHaveAttribute('aria-current', 'page');
  fireEvent.click(groups);
  expect(navigate).toHaveBeenLastCalledWith('groups');
  for (const [term, target] of [
    ['单聊', ['chat']], ['群聊', ['groups']], ['定时任务', ['tasks', 'scheduled']],
    ['任务', ['tasks']], ['手动执行', ['tasks', 'manual']], ['自动执行', ['tasks', 'scheduled']],
    ['手动任务', ['tasks', 'manual']], ['待办事项', ['memos']], ['备忘录', ['memos']],
  ] as const) {
    fireEvent.click(open);
    const input = await screen.findByRole('searchbox');
    fireEvent.change(input, { target: { value: term } });
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(navigate).toHaveBeenLastCalledWith(...target);
  }
});

test('the more menu keeps every management destination and preferences reachable', async () => {
  localStorage.setItem('weiagent-locale', 'en');
  const navigate = vi.fn();
  render(<I18nProvider><FeedbackProvider><Sidebar activeNav="chat" settings={settings} onNavChange={navigate} onSettingsSave={vi.fn()} /></FeedbackProvider></I18nProvider>);
  fireEvent.click(screen.getByRole('button', { name: 'More' }));
  const more = await screen.findByRole('dialog', { name: 'More' });
  expect(within(more).getByRole('button', { name: 'Agents' })).toBeVisible();
  expect(within(more).getByRole('button', { name: '中文' })).toBeVisible();
  fireEvent.click(within(more).getByRole('button', { name: 'Settings' }));
  expect(navigate).toHaveBeenCalledWith('settings');
  expect(screen.queryByRole('dialog', { name: 'More' })).not.toBeInTheDocument();
});

test('polls group status without reloading unchanged tasks or transcript', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const finishedTask: GroupDispatch = {
    id: 'finished-task', group_id: 'team', conversation_id: 'topic-a', child_conversation_id: 'child',
    agent_id: 'member', prompt: 'Draw the poster', direct: false, status: 'done', outcome: 'completed',
    report: 'Poster ready', run_id: null, coordinator_run_id: null, created_at: '2026-12-03T00:00:00Z',
    updated_at: '2026-12-03T00:00:01Z',
  };
  vi.mocked(api.readGroupTasks).mockResolvedValue([finishedTask]);
  render(panel({ mode: 'groups', activeAgentId: 'member' }));
  fireEvent.click(await screen.findByRole('button', { name: /Product team/ }));
  fireEvent.click(await screen.findByRole('button', { name: /First topic/ }));
  await waitFor(() => expect(api.readConversationMessages).toHaveBeenCalledWith('topic-a', undefined, expect.any(Number)));
  await waitFor(() => expect(api.readGroupTasks).toHaveBeenCalledWith('topic-a'));

  const transcriptCalls = vi.mocked(api.readConversationMessages).mock.calls.length;
  const taskPolls = vi.mocked(api.readGroupTasks).mock.calls.length;
  const syncPolls = vi.mocked(api.readGroupSync).mock.calls.length;
  await new Promise((resolve) => setTimeout(resolve, 1200));

  expect(vi.mocked(api.readGroupSync).mock.calls.length).toBeGreaterThan(syncPolls);
  expect(vi.mocked(api.readGroupTasks).mock.calls.length).toBe(taskPolls);
  expect(vi.mocked(api.readConversationMessages).mock.calls.length).toBe(transcriptCalls);
});


test('restores the current group and its selected conversation after a refresh', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  writePersistedActiveGroupId('team');
  writePersistedConversationId('group:team', 'topic-b');

  render(panel({ mode: 'groups', activeAgentId: 'member' }));

  expect(await screen.findByRole('button', { name: 'Group settings' })).toBeVisible();
  await waitFor(() => expect(api.readConversationMessages).toHaveBeenCalledWith('topic-b', undefined, expect.any(Number)));
  expect(screen.getByRole('button', { name: /Second topic/ }).closest('.conversation-row')).toHaveClass('is-active');
});


test('opens group settings from the group title instead of coordinator settings', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const onOpenAgentSettings = vi.fn();
  render(panel({ mode: 'groups', activeAgentId: 'member', onOpenAgentSettings }));

  fireEvent.click(await screen.findByRole('button', { name: /Product team/ }));
  const settingsButton = await screen.findByRole('button', { name: 'Group settings' });
  fireEvent.click(settingsButton);

  expect(screen.getByRole('dialog')).toBeVisible();
  expect(screen.getByRole('heading', { name: 'Group settings' })).toBeVisible();
  expect(onOpenAgentSettings).not.toHaveBeenCalled();
});

test('reconciles messages received from WeChat even when group tasks do not change', async () => {
  vi.clearAllMocks();
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  vi.mocked(api.readGroupTasks).mockResolvedValue([]);
  const { container } = render(panel({ mode: 'groups', activeAgentId: 'member' }));
  fireEvent.click(await screen.findByRole('button', { name: /Product team/ }));
  fireEvent.click(await screen.findByRole('button', { name: /First topic/ }));
  await waitFor(() => expect(api.readConversationMessages).toHaveBeenCalledWith('topic-a', undefined, expect.any(Number)));
  await waitFor(() => expect(api.readActiveConversationRun).toHaveBeenCalledWith('topic-a'));
  vi.mocked(api.readGroupSync).mockResolvedValueOnce({ message_count: 2, updated_at: '2026-12-03T01:00:00Z', revision: '2', run: null });
  vi.mocked(api.readConversationMessages).mockResolvedValue({ messages: [{ id: 'external-reply', agent_id: 'main', conversation_id: 'topic-a', role: 'assistant', content: 'Reply from WeChat', status: 'done', created_at: '2026-12-03T01:00:00Z' }], has_more: false, next_cursor: null, usage: { total_tokens: 0, input_tokens: 0, output_tokens: 0, cache_write_tokens: 0, cache_read_tokens: 0 } });
  await waitFor(() => expect(container.querySelector('.message-list-virtualizer')).toBeInTheDocument(), { timeout: 3000 });
});

test('an unselected chat has one central recovery action and hides the inactive composer', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const onCreateAgent = vi.fn();
  const onAgentChange = vi.fn();
  const { container, rerender } = render(panel({ agents: [], onCreateAgent }));
  const main = screen.getByRole('region', { name: 'Conversation' });
  await waitFor(() => expect(main.querySelector('.empty-state-action')).not.toBeNull());
  expect(main.querySelector('.configuration-required')).toBeNull();
  expect(container.querySelector('.chat-composer-stack')).toHaveAttribute('hidden');
  const action = main.querySelector<HTMLButtonElement>('.empty-state-action button')!;
  fireEvent.click(action);
  expect(onCreateAgent).toHaveBeenCalledOnce();
  rerender(panel({ onAgentChange }));
  fireEvent.click(main.querySelector<HTMLButtonElement>('.empty-state-action button')!);
  expect(onAgentChange).toHaveBeenCalledWith('main');
  rerender(panel({ activeAgentId: 'member' }));
  expect(container.querySelector('.chat-composer-stack')).not.toHaveAttribute('hidden');
});

const thinkingProvider: ModelProvider = {
  id: 'provider-1',
  provider_type: 'openai_compatible',
  name: 'Test provider',
  base_url: 'https://api.example.com/v1',
  has_api_key: true,
  masked_api_keys: ['****-key'],
  key_strategy: 'failover',
  models: ['thinking-model', 'plain-model'],
  model_configs: [
    { model_id: 'thinking-model', multimodal: false, thinking: true, context_size: 128000 },
    { model_id: 'plain-model', multimodal: false, thinking: false, context_size: 128000 },
  ],
  extra_body: null,
  created_at: '2026-12-03T00:00:00Z',
  updated_at: '2026-12-03T00:00:00Z',
};

const thinkingAgent: Agent = {
  ...agents[0],
  model_provider_id: 'provider-1',
  model_id: 'thinking-model',
};

test('places the thinking level after the model selector in the chat header', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const { container } = render(panel({
    activeAgentId: 'main',
    agents: [thinkingAgent],
    providers: [thinkingProvider],
  }));
  const controls = await waitFor(() => {
    const element = container.querySelector<HTMLElement>('.chat-header-controls');
    expect(element).not.toBeNull();
    return element as HTMLElement;
  });
  const modelSelect = within(controls).getByRole('combobox', { name: 'Select model' });
  const thinkingButton = within(controls).getByRole('button', { name: 'Thinking' });

  expect(modelSelect.compareDocumentPosition(thinkingButton) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(thinkingButton).toHaveTextContent('Thinking · High');
  expect(thinkingButton).toHaveClass('is-active');
  expect(container.querySelector('.composer-toolbar .composer-settings-toggle')).toBeNull();
  expect(within(container.querySelector<HTMLElement>('.composer-toolbar')!).queryByRole('button', { name: 'Thinking' })).not.toBeInTheDocument();

  fireEvent.click(thinkingButton);
  expect(thinkingButton).toHaveAttribute('aria-expanded', 'true');
  const menu = screen.getByRole('menu', { name: 'Thinking' });
  expect(within(menu).getByRole('menuitemradio', { name: 'High' })).toHaveAttribute('aria-checked', 'true');

  fireEvent.click(within(menu).getByRole('menuitemradio', { name: 'Medium' }));
  expect(thinkingButton).toHaveTextContent('Thinking · Medium');
  expect(thinkingButton).toHaveAttribute('aria-expanded', 'false');
  expect(screen.queryByRole('menu')).not.toBeInTheDocument();
});

test('hides the thinking level when the selected model does not support thinking', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  render(panel({
    activeAgentId: 'main',
    agents: [{ ...thinkingAgent, model_id: 'plain-model' }],
    providers: [thinkingProvider],
  }));

  await screen.findByRole('combobox', { name: 'Select model' });
  expect(screen.queryByRole('button', { name: 'Thinking' })).not.toBeInTheDocument();
});

test('opens the requested group conversation when navigated from a group task run', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const onGroupOpened = vi.fn();
  const onConversationOpened = vi.fn();
  render(panel({
    mode: 'groups',
    openGroupId: 'team',
    openConversationId: 'topic-b',
    onGroupOpened,
    onConversationOpened,
  }));

  await waitFor(() => expect(onGroupOpened).toHaveBeenCalled());
  await waitFor(() => expect(onConversationOpened).toHaveBeenCalled());
  expect(api.listConversations).toHaveBeenCalledWith('group:team');
  expect(api.readConversationMessages).toHaveBeenCalledWith('topic-b', undefined, expect.any(Number));
});

test('labels each chat list and history without a second mode switcher', async () => {
  localStorage.clear();
  localStorage.setItem('weiagent-locale', 'en');
  const { rerender } = render(panel({ mode: 'agents' }));
  expect(screen.getByRole('heading', { name: 'Direct' })).toBeVisible();
  expect(screen.queryByRole('tablist')).toBeNull();
  rerender(panel({ mode: 'agents', activeAgentId: 'member' }));
  expect(screen.getByRole('heading', { name: 'Direct chat history' })).toBeVisible();

  rerender(panel({ mode: 'groups' }));
  expect(screen.getByRole('heading', { name: 'Groups' })).toBeVisible();
  fireEvent.click(await screen.findByRole('button', { name: /Product team/ }));
  expect(screen.getByRole('heading', { name: 'Group chat history' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Select a group' }));
  expect(screen.getByRole('heading', { name: 'Groups' })).toBeVisible();
  expect(screen.queryByRole('tablist')).toBeNull();
});
