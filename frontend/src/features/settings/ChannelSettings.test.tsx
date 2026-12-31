import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import { ChannelSettings } from './ChannelSettings';
import { connectFeishu, pairFeishu, connectChannel, createConversation, disconnectChannel, listAgents, listChannels, listConversations, listGroups, saveChannel } from '../../api';
import type { Agent, ChatChannel } from '../../types';

vi.mock('../../api', () => ({
  connectFeishu: vi.fn(), pairFeishu: vi.fn(), connectChannel: vi.fn(), createConversation: vi.fn(), deleteChannel: vi.fn(), disconnectChannel: vi.fn(),
  listAgents: vi.fn(), listChannels: vi.fn(), listConversations: vi.fn(), listGroups: vi.fn(), retryChannelMessages: vi.fn(), saveChannel: vi.fn(), submitChannelPin: vi.fn(),
}));
vi.mock('qrcode', () => ({ default: { toDataURL: vi.fn().mockResolvedValue('data:image/png;base64,qr') } }));
const agent = { id: 'agent-1', name: '研究员', is_builtin: false } as Agent;
const group = { id: 'group-1', name: '相亲相爱一家人', member_ids: ['member-1'], coordinator_agent_id: 'ceo', created_at: '', updated_at: '' };
const conversation = { id: 'session-1', agent_id: 'ceo', title: '日常聊天', message_count: 0, is_pinned: false, created_at: '', updated_at: '' };
const channel: ChatChannel = { id: 'channel-1', kind: 'weixin', name: '我的微信', group_id: group.id, conversation_id: conversation.id, enabled: true, status: 'disconnected', last_error: null, connected: false, binding_valid: true, group_name: group.name, conversation_title: conversation.title, pending_messages: 0, failed_messages: 0, inbound_queue: { total: 0, items: [] }, qr_content: null, login_status: null, login_expires_at: null, binding_mode: null, auth_url: null, auth_status: null, verify_pin: false, last_received_at: null, last_sent_at: null };
function mount() { return render(<I18nProvider><FeedbackProvider><ChannelSettings /></FeedbackProvider></I18nProvider>); }

beforeEach(() => {
  vi.clearAllMocks(); sessionStorage.clear(); localStorage.setItem('weiagent-locale', 'zh');
  vi.mocked(listAgents).mockResolvedValue([agent]);
  vi.mocked(listChannels).mockResolvedValue([]); vi.mocked(listGroups).mockResolvedValue([group]); vi.mocked(listConversations).mockResolvedValue([conversation]);
  vi.mocked(saveChannel).mockResolvedValue(channel); vi.mocked(disconnectChannel).mockResolvedValue();
});

test('binds an existing conversation without altering history or starting login', async () => {
  const user = userEvent.setup(); mount();
  await user.click(await screen.findByRole('button', { name: '新增渠道' }));
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '配置绑定' }));
  const dialog = screen.getByRole('dialog');
  await user.selectOptions(within(dialog).getByLabelText(/WeiAgent 绑定对象/), `group:${group.id}`);
  await waitFor(() => expect(listConversations).toHaveBeenCalledWith('group:group-1'));
  const sessions = within(dialog).getByLabelText(/WeiAgent 默认会话/);
  await within(sessions).findByRole('option', { name: conversation.title });
  expect(within(sessions).getAllByRole('option').map(option => option.getAttribute('value')))
    .toEqual(['', '__new__', conversation.id]);
  await user.selectOptions(sessions, conversation.id);
  await user.click(within(dialog).getByRole('button', { name: '保存' }));
  await waitFor(() => expect(saveChannel).toHaveBeenCalledWith({ name: '我的微信', group_id: group.id, conversation_id: conversation.id, enabled: true }, undefined));
  expect(createConversation).not.toHaveBeenCalled(); expect(connectChannel).not.toHaveBeenCalled();
  expect(await screen.findByRole('button', { name: '扫码连接' })).toBeVisible();
});

test('failed saves reuse a newly created conversation on retry', async () => {
  const user = userEvent.setup();
  vi.mocked(createConversation).mockResolvedValue({ ...conversation, id: 'new-session', title: '旅行计划' });
  vi.mocked(saveChannel).mockRejectedValueOnce(new Error('connection lost')).mockResolvedValueOnce(channel);
  mount();
  await user.click(await screen.findByRole('button', { name: '新增渠道' }));
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '配置绑定' }));
  const dialog = screen.getByRole('dialog');
  await user.selectOptions(within(dialog).getByLabelText(/WeiAgent 绑定对象/), `group:${group.id}`);
  await waitFor(() => expect(within(dialog).getByLabelText(/WeiAgent 默认会话/)).toBeEnabled());
  await user.selectOptions(within(dialog).getByLabelText(/WeiAgent 默认会话/), '__new__');
  await user.type(within(dialog).getByLabelText('新会话名称'), '旅行计划');
  await user.click(within(dialog).getByRole('button', { name: '保存' }));
  expect(await within(dialog).findByRole('alert')).toHaveTextContent('渠道保存失败');
  await user.click(within(dialog).getByRole('button', { name: '保存' }));
  await waitFor(() => expect(saveChannel).toHaveBeenCalledTimes(2));
  expect(createConversation).toHaveBeenCalledTimes(1);
  expect(vi.mocked(saveChannel).mock.calls[1][0].conversation_id).toBe('new-session');
});

test('shows QR login and confirms before disconnecting', async () => {
  const user = userEvent.setup(); vi.mocked(listChannels).mockResolvedValue([channel]);
  const connecting = { ...channel, status: 'connecting', qr_content: 'https://weixin.qq.com/qr/test', login_status: 'wait', login_expires_at: new Date(Date.now() + 300000).toISOString() };
  vi.mocked(connectChannel).mockImplementation(async () => { vi.mocked(listChannels).mockResolvedValue([connecting]); return connecting; });
  mount(); await user.click(await screen.findByRole('button', { name: '扫码连接' }));
  const loginDialog = screen.getByRole('dialog');
  await user.click(within(loginDialog).getByRole('button', { name: '生成连接二维码' }));
  await waitFor(() => expect(connectChannel).toHaveBeenCalledWith(channel.id, { bind_owner_mode: 'self', verify_pin: false }));
  expect(await screen.findByAltText('微信连接二维码')).toBeVisible();
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '关闭' }));
  vi.mocked(listChannels).mockResolvedValue([{ ...channel, connected: true, status: 'connected', login_status: 'connected' }]);
  // The channel page refreshes by polling instead of exposing a manual refresh button.
  await user.click(await screen.findByRole('button', { name: '断开连接' }, { timeout: 4000 }));
  expect(disconnectChannel).not.toHaveBeenCalled();
  await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: '断开连接' }));
  await waitFor(() => expect(disconnectChannel).toHaveBeenCalledWith(channel.id));
});

test('reconnecting a connected channel starts a fresh login setup', async () => {
  const user = userEvent.setup();
  vi.mocked(listChannels).mockResolvedValue([{ ...channel, connected: true, status: 'connected', login_status: 'connected' }]);
  mount();
  await user.click(await screen.findByRole('button', { name: '重新扫码' }));
  const dialog = screen.getByRole('dialog');
  expect(within(dialog).getByText('绑定方式')).toBeVisible();
  expect(within(dialog).getByRole('button', { name: '生成连接二维码' })).toBeEnabled();
  expect(within(dialog).queryByText('微信已连接')).not.toBeInTheDocument();
});

test('invalid bindings can be edited but cannot connect', async () => {
  vi.mocked(listChannels).mockResolvedValue([{ ...channel, binding_valid: false, status: 'binding_invalid', group_name: null, conversation_title: null }]);
  mount(); expect(await screen.findByText('绑定失效')).toBeVisible();
  expect(screen.getByRole('button', { name: '扫码连接' })).toBeDisabled();
  expect(screen.getByRole('button', { name: '编辑绑定' })).toBeEnabled();
});


test('shows the bilingual command guide and English-only extension commands', async () => {
  const user = userEvent.setup();
  mount();
  await user.click((await screen.findByText('通用规则与斜杠命令')).closest('summary')!);
  expect(screen.getByText('/help · /帮助')).toBeVisible();
  expect(screen.getByText('/queue · /排队')).not.toBeVisible();
  await user.click(screen.getByRole('tab', { name: '任务' }));
  expect(screen.getByText('/queue · /排队')).toBeVisible();
  expect(screen.getByText(/可引导正在执行的任务/)).toBeVisible();
  await user.click(screen.getByRole('button', { name: '复制 /guide' }));
  expect(await navigator.clipboard.readText()).toBe('/guide');
  expect(screen.getByText('/guide · /引导 [内容|#N]')).toBeInTheDocument();
  expect(screen.getByText('/goal · /目标 内容')).toBeInTheDocument();
  await user.click(screen.getByRole('tab', { name: '备忘与任务' }));
  expect(screen.getByText(/默认查看全部任务/)).toBeVisible();
  for (const command of ['/memo', '/memos', '/tasks', '/run']) {
    await user.click(screen.getByRole('button', { name: '复制 ' + command }));
    expect(await navigator.clipboard.readText()).toBe(command);
  }
  await user.click(screen.getByRole('tab', { name: '扩展' }));
  expect(screen.getByText('/skill #编号|名称 内容')).toBeVisible();
  expect(screen.getByText('/mcp #编号|名称 内容')).toBeInTheDocument();
  expect(screen.getByText('/tool #编号|名称 内容')).toBeInTheDocument();
  expect(screen.queryByText('/技能')).not.toBeInTheDocument();
  expect(screen.queryByText('/MCP服务')).not.toBeInTheDocument();
  expect(screen.queryByText('/工具')).not.toBeInTheDocument();
});

test('expands message activity independently for each channel', async () => {
  const user = userEvent.setup();
  vi.mocked(listChannels).mockResolvedValue([channel, { ...channel, id: 'second', name: '第二个微信' }]);
  mount();
  const [first, second] = await screen.findAllByRole('button', { name: '消息活动' });
  await user.click(first);
  expect(first).toHaveAttribute('aria-expanded', 'true');
  expect(second).toHaveAttribute('aria-expanded', 'false');
  expect(document.getElementById(first.getAttribute('aria-controls')!)).toBeVisible();
  await user.click(first);
  expect(first).toHaveAttribute('aria-expanded', 'false');
});

test('shows ordered inbound messages in the channel queue', async () => {
  vi.mocked(listChannels).mockResolvedValue([{
    ...channel,
    inbound_queue: {
      total: 3,
      items: [
        { key: 'queue-1', conversation_id: conversation.id, preview: '先检查登录流程', attachment_count: 0 },
        { key: 'queue-2', conversation_id: null, preview: '', attachment_count: 2 },
      ],
    },
  }]);
  mount();

  const queue = await screen.findByRole('region', { name: '消息队列' });
  expect(within(queue).getByText('共 3 条')).toBeVisible();
  expect(within(queue).getByText('先检查登录流程')).toBeVisible();
  expect(within(queue).getByText('[附件消息]')).toBeVisible();
  expect(within(queue).getByText('附件 2 个')).toBeVisible();
  expect(within(queue).getByText('还有 1 条排队消息')).toBeVisible();
});

test('creates a Feishu channel, connects privately and generates a pairing command', async () => {
  const user = userEvent.setup();
  const created: ChatChannel = { ...channel, kind: 'feishu', name: '我的飞书' };
  vi.mocked(saveChannel).mockImplementation(async () => {
    vi.mocked(listChannels).mockResolvedValue([created]);
    return created;
  });
  vi.mocked(connectFeishu).mockImplementation(async () => {
    const saved = { ...created, configured: true, feishu_app_id: 'cli_example', status: 'pending_binding' };
    vi.mocked(listChannels).mockResolvedValue([saved]);
    return saved;
  });
  vi.mocked(pairFeishu).mockResolvedValue({ code: '000123', expires_at: Math.floor(Date.now() / 1000) + 300 });
  mount();
  await user.click(await screen.findByRole('button', { name: '新增渠道' }));
  await user.click(screen.getByRole('radio', { name: '飞书' }));
  await user.click(screen.getByRole('button', { name: '配置绑定' }));
  await user.selectOptions(screen.getByLabelText(/WeiAgent 绑定对象/), `group:${group.id}`);
  await waitFor(() => expect(screen.getByLabelText(/WeiAgent 默认会话/)).toBeEnabled());
  await user.selectOptions(screen.getByLabelText(/WeiAgent 默认会话/), conversation.id);
  await user.click(screen.getByRole('button', { name: '保存' }));
  const routing = await screen.findByLabelText('飞书群聊接入方式');
  expect(screen.getByText('2 项必选')).toBeVisible();
  await user.selectOptions(routing, 'chat');
  expect(screen.getByText('3 项必选')).toBeVisible();
  const groupScope = screen.getByText('im:message.group_at_msg:readonly').closest('details')!;
  expect(groupScope.querySelector('summary')).toHaveTextContent('必选');
  await user.selectOptions(routing, 'off');
  expect(screen.getByText('2 项必选')).toBeVisible();
  await user.type(await screen.findByLabelText(/App ID/), 'cli_example');
  await user.type(screen.getByLabelText(/App Secret/), 'test-secret');
  expect(JSON.stringify(sessionStorage)).not.toContain('test-secret');
  expect(vi.mocked(saveChannel).mock.calls[0][0].kind).toBe('feishu');
  await user.click(screen.getByRole('button', { name: '保存并连接' }));
  const events = (await screen.findByText('事件与回调 → 事件配置')).closest('details')!;
  const callbacks = screen.getByText('事件与回调 → 回调配置').closest('details')!;
  const permissions = screen.getByText('权限管理').closest('details')!;
  expect(screen.getByRole('link', { name: '打开飞书开放平台' }).closest('header')).toBeInTheDocument();
  for (const step of [permissions, events, callbacks]) {
    expect(step).not.toHaveAttribute('open');
    await user.click(step.querySelector('summary')!);
  }
  expect(permissions).toHaveAttribute('open');
  expect(within(permissions).getAllByRole('listitem')).toHaveLength(7);
  for (const [scope, requirement] of [
    ['im:message.p2p_msg:readonly', '必选'], ['im:message:send_as_bot', '必选'],
    ['im:message.group_at_msg:readonly', '按需'], ['im:message:readonly', '按需'],
    ['im:resource:upload', '按需'], ['im:chat:read', '可选'],
    ['im:message.group_at_msg.include_bot:readonly', '替代'],
  ]) {
    const item = within(permissions).getByText(scope).closest('details')!;
    expect(item).not.toHaveAttribute('open');
    expect(item.querySelector('summary')).toHaveTextContent(requirement);
  }
  const mentions = within(permissions).getByText('im:message.group_at_msg.include_bot:readonly').closest('details')!;
  const download = within(permissions).getByText('im:message:readonly').closest('details')!;
  await user.click(mentions.querySelector('summary')!);
  await user.click(download.querySelector('summary')!);
  expect(within(mentions).getByText(/WeiAgent 会忽略/)).toBeVisible();
  await user.click(within(download).getByRole('button', { name: '复制 im:message.history:readonly' }));
  expect(await navigator.clipboard.readText()).toBe('im:message.history:readonly');
  await user.click(mentions.querySelector('summary')!);
  expect(mentions).not.toHaveAttribute('open');
  expect(download).toHaveAttribute('open');
  await user.click(permissions.querySelector('summary')!);
  expect(permissions).not.toHaveAttribute('open');
  expect(events).toHaveAttribute('open');
  expect(events).toHaveTextContent('im.message.receive_v1');
  expect(events).toHaveTextContent('必选');
  expect(callbacks).toHaveAttribute('open');
  expect(callbacks).toHaveTextContent('可选');
  await user.click(within(callbacks).getByRole('button', { name: '复制 card.action.trigger' }));
  expect(await navigator.clipboard.readText()).toBe('card.action.trigger');
  await user.click(screen.getByRole('button', { name: '生成配对码' }));
  expect(await screen.findByText('/bind 000123')).toBeVisible();
  await user.click(screen.getByRole('button', { name: '复制' }));
  expect(await navigator.clipboard.readText()).toBe('/bind 000123');
  expect(connectFeishu).toHaveBeenCalledWith(channel.id, 'cli_example', 'test-secret', expect.objectContaining({ group_mode: 'off', allowed_chats: [] }));
  expect(connectChannel).not.toHaveBeenCalled();
  expect(screen.queryByLabelText(/App Secret/)).toBeNull();
  await user.click(screen.getByRole('button', { name: '修改连接设置' }));
  expect(screen.getByLabelText(/App Secret/)).toHaveValue('');
});

test('saves and reloads Feishu member scopes separately from task destinations', async () => {
  const user = userEvent.setup();
  const connected: ChatChannel = {
    ...channel, kind: 'feishu', configured: true, connected: true, feishu_app_id: 'cli_demo', status: 'connected',
  };
  vi.mocked(listChannels).mockResolvedValue([connected]);
  vi.mocked(connectFeishu).mockImplementation(async (_, __, ___, options) => {
    const saved = { ...connected, feishu_options: options };
    vi.mocked(listChannels).mockResolvedValue([saved]);
    return saved;
  });
  mount();
  const edit = async () => {
    await user.click(await screen.findByRole('button', { name: '配置飞书连接' }));
    await user.click(screen.getByRole('button', { name: '修改连接设置' }));
    await user.click(screen.getByText(/^授权飞书用户/));
  };
  await edit();
  expect(screen.getByLabelText('任务通知目标')).toHaveValue('owner');
  await user.selectOptions(screen.getByLabelText('飞书群聊接入方式'), 'chat');
  await user.type(screen.getByLabelText(/允许的飞书群 ID/), 'oc_chat, oc_reports');
  await user.click(screen.getByText(/^飞书群备注/));
  await user.type(screen.getByLabelText('飞书群 oc_reports 的备注'), '项目日报');
  await user.click(screen.getByRole('button', { name: '添加成员' }));
  const save = () => user.click(screen.getByRole('button', { name: '保存并连接' }));
  expect(screen.getByLabelText('成员 1 权限')).toHaveValue('chat');
  await user.type(screen.getByLabelText('成员 1 Open ID'), 'ou_guest');
  await save();
  expect(await screen.findByRole('alert')).toHaveTextContent('请检查授权成员');
  await user.click(screen.getByRole('checkbox', { name: 'oc_chat' }));
  await user.selectOptions(screen.getByLabelText('成员 1 权限'), 'execute');
  await user.selectOptions(screen.getByLabelText('任务通知目标'), 'both');
  await save();
  expect(await screen.findByRole('alert')).toHaveTextContent('请选择至少一个允许的飞书群');
  expect(connectFeishu).not.toHaveBeenCalled();
  await user.click(within(screen.getByRole('group', { name: '接收通知的飞书群' })).getByLabelText('项目日报 (oc_reports)'));
  await save();
  expect(connectFeishu).toHaveBeenCalledWith(connected.id, 'cli_demo', '', expect.objectContaining({
    members: [{ open_id: 'ou_guest', private: false, execute: true, chats: ['oc_chat'] }],
    notifications: true, notification_target: 'both', notification_chats: ['oc_reports'], chat_labels: { oc_reports: '项目日报' },
  }));
  await user.click(within(screen.getByRole('dialog')).getAllByRole('button', { name: '关闭' }).at(-1)!);
  await user.click(screen.getByText('飞书群聊 · 2 个'));
  expect(screen.getByText('接收任务通知').closest('li')).toHaveTextContent('项目日报 (oc_reports)');
  expect(screen.getByText('oc_chat').closest('li')).not.toHaveTextContent('接收任务通知');
  await edit();
  expect(screen.getByLabelText('飞书群 oc_reports 的备注')).toHaveValue('项目日报');
  expect(screen.getByLabelText('成员 1 Open ID')).toHaveValue('ou_guest');
  expect(screen.getByLabelText('允许私聊')).not.toBeChecked();
  expect(screen.getByLabelText('任务通知目标')).toHaveValue('both');
  await user.click(screen.getByRole('button', { name: '移除成员 1' }));
  await user.selectOptions(screen.getByLabelText('任务通知目标'), 'off');
  await user.selectOptions(screen.getByLabelText('飞书群聊接入方式'), 'off');
  await save();
  expect(connectFeishu).toHaveBeenLastCalledWith(connected.id, 'cli_demo', '', expect.objectContaining({
    members: [], notifications: false, notification_chats: [], chat_labels: {}, allowed_chats: [],
  }));
});


test('searches WeiAgent bindings without submitting the form or confusing duplicate group names', async () => {
  const user = userEvent.setup();
  const groups = Array.from({ length: 8 }, (_, i) => ({ ...group, name: i < 2 ? '开发' : '项目' + i, id: 'group-' + i }));
  vi.mocked(listGroups).mockResolvedValue(groups);
  vi.mocked(listConversations).mockResolvedValue(groups.map((g) => ({ ...conversation, id: g.id, title: g.name })));
  mount();
  await user.click(await screen.findByRole('button', { name: '新增渠道' }));
  await user.click(screen.getByRole('button', { name: '配置绑定' }));
  await user.type(screen.getByLabelText('搜索智能体、群聊名称或 ID'), '开发');
  const picker = screen.getByLabelText(/WeiAgent 绑定对象/);
  expect(within(picker).getByRole('option', { name: '开发 · group-0' })).toBeInTheDocument();
  expect(within(picker).queryByRole('option', { name: '项目5' })).toBeNull();
  await user.selectOptions(picker, 'group:group-1');
  expect(listConversations).toHaveBeenCalledWith('group:group-1');
  await user.type(await screen.findByLabelText('搜索会话名称或 ID'), '项目5');
  await user.selectOptions(screen.getByLabelText(/WeiAgent 默认会话/), 'group-5');
  await user.type(screen.getByLabelText('搜索智能体、群聊名称或 ID'), 'group-6{Enter}');
  expect(saveChannel).not.toHaveBeenCalled();
  expect(picker).toHaveValue('group:group-1');
  await user.selectOptions(picker, 'group:group-6');
  expect(screen.getByLabelText(/WeiAgent 默认会话/)).toHaveValue('');
  expect(screen.getByRole('button', { name: '保存' })).toBeDisabled();
});

test('creates a WeChat direct conversation without requiring an agent group', async () => {
  const user = userEvent.setup();
  vi.mocked(listGroups).mockResolvedValue([]);
  vi.mocked(listConversations).mockResolvedValue([]);
  vi.mocked(createConversation).mockResolvedValue({ ...conversation, agent_id: agent.id });
  mount();
  await user.click(await screen.findByRole('button', { name: '新增渠道' }));
  await user.click(screen.getByRole('button', { name: '配置绑定' }));
  const picker = screen.getByLabelText(/WeiAgent 绑定对象/);
  expect(within(picker).getAllByRole('group').map((g) => g.getAttribute('label'))).toEqual(['单个智能体', 'WeiAgent 智能体群聊']);
  await user.selectOptions(picker, agent.id);
  expect(listConversations).toHaveBeenCalledWith(agent.id);
  await user.selectOptions(screen.getByLabelText(/WeiAgent 默认会话/), '__new__');
  await user.type(screen.getByLabelText('新会话名称'), '私人助理');
  await user.click(screen.getByRole('button', { name: '保存' }));
  expect(createConversation).toHaveBeenCalledWith(agent.id, { title: '私人助理' });
  expect(saveChannel).toHaveBeenCalledWith({ name: '我的微信', agent_id: agent.id, conversation_id: conversation.id, enabled: true }, undefined);
});

test('rebinds Feishu to an agent, clears stale sessions and keeps the direct target on pause', async () => {
  const user = userEvent.setup();
  const before: ChatChannel = { ...channel, kind: 'feishu', connected: true, status: 'connected', name: '飞书助理' };
  const after: ChatChannel = { ...before, agent_id: agent.id, agent_name: agent.name, group_id: undefined, group_name: null, conversation_id: 'direct' };
  vi.mocked(listChannels).mockResolvedValue([before]);
  vi.mocked(listConversations).mockImplementation(async (id) => id === agent.id
    ? [{ ...conversation, agent_id: id, id: 'direct', title: '仅限单聊' }] : [conversation]);
  vi.mocked(saveChannel).mockImplementation(async ({ enabled }) => {
    const saved = { ...after, enabled };
    vi.mocked(listChannels).mockResolvedValue([saved]);
    return saved;
  });
  mount();
  await user.click(await screen.findByRole('button', { name: '编辑绑定' }));
  const picker = screen.getByLabelText(/WeiAgent 绑定对象/);
  expect(picker).toHaveValue('group:' + group.id);
  await user.selectOptions(picker, agent.id);
  expect(screen.getByLabelText(/WeiAgent 默认会话/)).toHaveValue('');
  expect(screen.getByRole('button', { name: '保存' })).toBeDisabled();
  expect(screen.queryByRole('option', { name: conversation.title })).toBeNull();
  await user.selectOptions(screen.getByLabelText(/WeiAgent 默认会话/), 'direct');
  await user.click(screen.getByRole('button', { name: '保存' }));
  expect(saveChannel).toHaveBeenCalledWith({ kind: 'feishu', name: before.name, agent_id: agent.id, conversation_id: 'direct', enabled: true }, before.id);
  expect(await screen.findByText('WeiAgent 智能体单聊')).toBeVisible();
  expect(screen.getByText(agent.name)).toBeVisible();
  await user.click(screen.getByRole('button', { name: '暂停接收' }));
  expect(saveChannel).toHaveBeenLastCalledWith({ name: before.name, agent_id: agent.id, conversation_id: 'direct', enabled: false }, before.id);
  await user.click(await screen.findByRole('button', { name: '恢复连接' }));
  expect(saveChannel).toHaveBeenLastCalledWith({ name: before.name, agent_id: agent.id, conversation_id: 'direct', enabled: true }, before.id);
  expect(connectFeishu).not.toHaveBeenCalled();
});
