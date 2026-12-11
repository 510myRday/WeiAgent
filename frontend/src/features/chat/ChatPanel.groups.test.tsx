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
import { writeComposerDraft } from './composerDrafts';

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
  return <I18nProvider><FeedbackProvider><ChatPanel agents={agents} providers={[]} activeAgentId="" isVisible onAgentChange={vi.fn()} onAgentEdit={vi.fn()} onProviderEdit={vi.fn()} onOpenAgentSettings={vi.fn()} onOpenMain={vi.fn()} onBackToList={vi.fn()} onCreateAgent={vi.fn()} settings={settings} latestConversationUpdatedAtByAgent={{}} onAgentActivity={vi.fn()} onUnreadCountChange={vi.fn()} {...overrides} /></FeedbackProvider></I18nProvider>;
}

const chatProvider: ModelProvider = {
  id: 'chat-provider', provider_type: 'openai_compatible', name: 'Chat provider',
  base_url: 'https://example.com', has_api_key: true, masked_api_keys: [], key_strategy: 'failover',
  models: ['chat-model'], model_configs: [], extra_body: {}, created_at: '', updated_at: '',
};
const imageProvider: ModelProvider = {
  ...chatProvider, id: 'image-provider', provider_type: 'openai_images', name: 'Image provider', models: ['image-model'],
};
const modelAgents = agents.map((agent) => ({
  ...agent,
  model_provider_id: agent.id === 'main' ? imageProvider.id : chatProvider.id,
  model_id: agent.id === 'main' ? 'image-model' : 'chat-model',
}));

test('ignores a saved image mode when the current agent uses a chat model', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  await writeComposerDraft('member:new', { attachments: [], mentions: [], shortcuts: [], generationMode: 'image', planMode: false });
  render(panel({ agents: modelAgents, providers: [chatProvider, imageProvider], activeAgentId: 'member' }));
  await waitFor(() => expect(screen.getByRole('textbox', { name: 'Message' })).toBeEnabled());
  expect(screen.queryByRole('textbox', { name: 'Image prompt' })).not.toBeInTheDocument();
  const input = screen.getByRole('textbox', { name: 'Message' });
  fireEvent.change(input, { target: { value: 'Create a single HTML page' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  await waitFor(() => expect(api.createMessageRun).toHaveBeenCalled());
  expect(vi.mocked(api.createMessageRun).mock.lastCall?.[5]).toBe('chat');
});

test('switching from an image group to a chat agent uses that agent model and chat protocol', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  writePersistedActiveGroupId('team');
  await writeComposerDraft('member:new', null);
  const props = { agents: modelAgents, providers: [chatProvider, imageProvider], activeAgentId: 'member' };
  const { rerender } = render(panel({ ...props, mode: 'groups' }));
  expect(await screen.findByRole('textbox', { name: 'Image prompt' })).toBeEnabled();

  rerender(panel({ ...props, mode: 'agents' }));
  const input = await screen.findByRole('textbox', { name: 'Message' });
  expect(screen.getByRole('combobox', { name: 'Select model' })).toHaveValue(JSON.stringify([chatProvider.id, 'chat-model']));
  expect(screen.queryByRole('textbox', { name: 'Image prompt' })).not.toBeInTheDocument();
  fireEvent.change(input, { target: { value: 'Continue normal chat' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  await waitFor(() => expect(vi.mocked(api.createMessageRun).mock.lastCall?.[1]).toBe('Continue normal chat'));
  expect(vi.mocked(api.createMessageRun).mock.lastCall?.[5]).toBe('chat');
});

test('a pending model change does not affect another agent with the same saved model', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const chatAgents = modelAgents.map((agent) => ({ ...agent, model_provider_id: chatProvider.id, model_id: 'chat-model' }));
  const props = { agents: chatAgents, providers: [chatProvider, imageProvider], onAgentEdit: vi.fn().mockResolvedValue(chatAgents[0]) };
  const { rerender } = render(panel({ ...props, activeAgentId: 'main' }));
  fireEvent.change(screen.getByRole('combobox', { name: 'Select model' }), { target: { value: JSON.stringify([imageProvider.id, 'image-model']) } });
  expect(screen.getByRole('textbox', { name: 'Image prompt' })).toBeInTheDocument();

  rerender(panel({ ...props, activeAgentId: 'member' }));
  expect(screen.getByRole('textbox', { name: 'Message' })).toBeEnabled();
  expect(screen.getByRole('combobox', { name: 'Select model' })).toHaveValue(JSON.stringify([chatProvider.id, 'chat-model']));
  await waitFor(() => expect(props.onAgentEdit).toHaveBeenCalledWith('main', { model_provider_id: imageProvider.id, model_id: 'image-model' }));
  expect(props.onAgentEdit).not.toHaveBeenCalledWith('member', expect.anything());
});

test('a saved chat draft cannot change the protocol for an image provider', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  await writeComposerDraft('main:new', { attachments: [], mentions: [], shortcuts: [], generationMode: 'chat', planMode: false });
  render(panel({ agents: modelAgents, providers: [chatProvider, imageProvider], activeAgentId: 'main' }));
  const input = await screen.findByRole('textbox', { name: 'Image prompt' });
  expect(input).toBeEnabled();
  fireEvent.change(input, { target: { value: 'Draw an image' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  await waitFor(() => expect(vi.mocked(api.createMessageRun).mock.lastCall?.[1]).toBe('Draw an image'));
  expect(vi.mocked(api.createMessageRun).mock.lastCall?.[5]).toBe('image');
});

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
  const { container } = render(<I18nProvider><FeedbackProvider><Sidebar activeNav="groups" settings={settings} onNavChange={navigate} onSettingsSave={vi.fn()} /></FeedbackProvider></I18nProvider>);
  expect([...container.querySelectorAll('nav button')].slice(0, 3).map((button) => button.getAttribute('aria-label'))).toEqual(['Chat', 'Group chats', 'Scheduled tasks']);
  const group = screen.getByRole('button', { name: 'Group chats' });
  expect(group).toHaveAttribute('aria-current', 'page');
  expect(screen.getByRole('button', { name: 'Chat' })).not.toHaveAttribute('aria-current');
  fireEvent.click(group);
  expect(navigate).toHaveBeenCalledWith('groups');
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

test('polls group task status without reloading the same transcript', async () => {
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
  await new Promise((resolve) => setTimeout(resolve, 1200));

  expect(vi.mocked(api.readGroupTasks).mock.calls.length).toBeGreaterThan(taskPolls);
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
  vi.mocked(api.listConversations).mockResolvedValue(fixtures.conversations.map((c) => c.id === 'topic-a' ? { ...c, message_count: 2, updated_at: '2026-12-03T01:00:00Z' } : c));
  vi.mocked(api.readConversationMessages).mockResolvedValue({ messages: [{ id: 'external-reply', agent_id: 'main', conversation_id: 'topic-a', role: 'assistant', content: 'Reply from WeChat', status: 'done', created_at: '2026-12-03T01:00:00Z' }], has_more: false, next_cursor: null, usage: { total_tokens: 0, input_tokens: 0, output_tokens: 0, cache_write_tokens: 0, cache_read_tokens: 0 } });
  await waitFor(() => expect(container.querySelector('.message-list-virtualizer')).toBeInTheDocument(), { timeout: 3000 });
});

test('an unselected chat has one central recovery action and hides the inactive composer', async () => {
  localStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  const onCreateAgent = vi.fn();
  const { container, rerender } = render(panel({ onCreateAgent }));
  const main = screen.getByRole('region', { name: 'Conversation' });
  await waitFor(() => expect(main.querySelector('.empty-state-action')).not.toBeNull());
  expect(main.querySelector('.configuration-required')).toBeNull();
  expect(container.querySelector('.chat-composer-stack')).toHaveAttribute('hidden');
  const action = main.querySelector<HTMLButtonElement>('.empty-state-action button')!;
  fireEvent.click(action);
  expect(onCreateAgent).toHaveBeenCalledOnce();
  rerender(panel({ activeAgentId: 'member' }));
  expect(container.querySelector('.chat-composer-stack')).not.toHaveAttribute('hidden');
});
