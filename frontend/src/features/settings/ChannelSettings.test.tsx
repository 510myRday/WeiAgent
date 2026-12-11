import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import { ChannelSettings } from './ChannelSettings';
import { connectChannel, createConversation, disconnectChannel, listChannels, listConversations, listGroups, saveChannel } from '../../api';
import type { ChatChannel } from '../../types';

vi.mock('../../api', () => ({
  connectChannel: vi.fn(), createConversation: vi.fn(), deleteChannel: vi.fn(), disconnectChannel: vi.fn(),
  listChannels: vi.fn(), listConversations: vi.fn(), listGroups: vi.fn(), retryChannelMessages: vi.fn(), saveChannel: vi.fn(), submitChannelPin: vi.fn(),
}));
vi.mock('qrcode', () => ({ default: { toDataURL: vi.fn().mockResolvedValue('data:image/png;base64,qr') } }));
const group = { id: 'group-1', name: '相亲相爱一家人', member_ids: ['member-1'], coordinator_agent_id: 'ceo', created_at: '', updated_at: '' };
const conversation = { id: 'session-1', agent_id: 'ceo', title: '日常聊天', message_count: 0, is_pinned: false, created_at: '', updated_at: '' };
const channel: ChatChannel = { id: 'channel-1', kind: 'weixin', name: '我的微信', group_id: group.id, conversation_id: conversation.id, enabled: true, status: 'disconnected', last_error: null, connected: false, binding_valid: true, group_name: group.name, conversation_title: conversation.title, pending_messages: 0, failed_messages: 0, inbound_queue: { total: 0, items: [] }, qr_content: null, login_status: null, login_expires_at: null, binding_mode: null, auth_url: null, auth_status: null, verify_pin: false, last_received_at: null, last_sent_at: null };
function mount() { return render(<I18nProvider><FeedbackProvider><ChannelSettings /></FeedbackProvider></I18nProvider>); }

beforeEach(() => {
  vi.clearAllMocks(); localStorage.setItem('weiagent-locale', 'zh');
  vi.mocked(listChannels).mockResolvedValue([]); vi.mocked(listGroups).mockResolvedValue([group]); vi.mocked(listConversations).mockResolvedValue([conversation]);
  vi.mocked(saveChannel).mockResolvedValue(channel); vi.mocked(disconnectChannel).mockResolvedValue();
});

test('binds an existing conversation without altering history or starting login', async () => {
  const user = userEvent.setup(); mount();
  await user.click(await screen.findByRole('button', { name: '新增渠道' }));
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '配置绑定' }));
  const dialog = screen.getByRole('dialog');
  await user.selectOptions(within(dialog).getByLabelText(/绑定群聊/), group.id);
  await waitFor(() => expect(listConversations).toHaveBeenCalledWith('group:group-1'));
  await user.selectOptions(within(dialog).getByLabelText(/绑定会话/), conversation.id);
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
  await user.selectOptions(within(dialog).getByLabelText(/绑定群聊/), group.id);
  await waitFor(() => expect(within(dialog).getByLabelText(/绑定会话/)).toBeEnabled());
  await user.selectOptions(within(dialog).getByLabelText(/绑定会话/), '__new__');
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
  mount();
  expect(await screen.findByText('/help · /帮助')).toBeInTheDocument();
  expect(screen.getByText('/queue · /排队')).toBeInTheDocument();
  expect(screen.getByText('/guide · /引导 [内容|#N]')).toBeInTheDocument();
  expect(screen.getByText('/goal · /目标 内容')).toBeInTheDocument();
  expect(screen.getByText('/skill #编号|名称 内容')).toBeInTheDocument();
  expect(screen.getByText('/mcp #编号|名称 内容')).toBeInTheDocument();
  expect(screen.getByText('/tool #编号|名称 内容')).toBeInTheDocument();
  expect(screen.queryByText('/技能')).not.toBeInTheDocument();
  expect(screen.queryByText('/MCP服务')).not.toBeInTheDocument();
  expect(screen.queryByText('/工具')).not.toBeInTheDocument();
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

  expect(await screen.findByText(/可引导正在执行的任务/)).toBeInTheDocument();
  const queue = await screen.findByRole('region', { name: '消息队列' });
  expect(within(queue).getByText('共 3 条')).toBeVisible();
  expect(within(queue).getByText('先检查登录流程')).toBeVisible();
  expect(within(queue).getByText('[附件消息]')).toBeVisible();
  expect(within(queue).getByText('附件 2 个')).toBeVisible();
  expect(within(queue).getByText('还有 1 条排队消息')).toBeVisible();
});
