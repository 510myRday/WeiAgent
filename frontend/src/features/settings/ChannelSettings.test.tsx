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
const channel: ChatChannel = { id: 'channel-1', kind: 'weixin', name: '我的微信', group_id: group.id, conversation_id: conversation.id, enabled: true, status: 'disconnected', last_error: null, connected: false, binding_valid: true, group_name: group.name, conversation_title: conversation.title, pending_messages: 0, failed_messages: 0, qr_content: null, login_status: null, login_expires_at: null, last_received_at: null, last_sent_at: null };
function mount() { return render(<I18nProvider><FeedbackProvider><ChannelSettings /></FeedbackProvider></I18nProvider>); }

beforeEach(() => {
  vi.clearAllMocks(); localStorage.setItem('weiagent-locale', 'zh');
  vi.mocked(listChannels).mockResolvedValue([]); vi.mocked(listGroups).mockResolvedValue([group]); vi.mocked(listConversations).mockResolvedValue([conversation]);
  vi.mocked(saveChannel).mockResolvedValue(channel); vi.mocked(disconnectChannel).mockResolvedValue();
});

test('binds an existing conversation without altering history or starting login', async () => {
  const user = userEvent.setup(); mount();
  await user.click((await screen.findAllByRole('button', { name: '添加微信渠道' }))[0]);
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
  mount(); await user.click((await screen.findAllByRole('button', { name: '添加微信渠道' }))[0]);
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
  expect(await screen.findByAltText('微信连接二维码')).toBeVisible();
  await user.click(within(screen.getByRole('dialog')).getByRole('button', { name: '关闭' }));
  vi.mocked(listChannels).mockResolvedValue([{ ...channel, connected: true, status: 'connected', login_status: 'connected' }]);
  await user.click(screen.getByRole('button', { name: '刷新' }));
  await user.click(await screen.findByRole('button', { name: '断开连接' }));
  expect(disconnectChannel).not.toHaveBeenCalled();
  await user.click(within(screen.getByRole('alertdialog')).getByRole('button', { name: '断开连接' }));
  await waitFor(() => expect(disconnectChannel).toHaveBeenCalledWith(channel.id));
});

test('invalid bindings can be edited but cannot connect', async () => {
  vi.mocked(listChannels).mockResolvedValue([{ ...channel, binding_valid: false, status: 'binding_invalid', group_name: null, conversation_title: null }]);
  mount(); expect(await screen.findByText('绑定失效')).toBeVisible();
  expect(screen.getByRole('button', { name: '扫码连接' })).toBeDisabled();
  expect(screen.getByRole('button', { name: '编辑绑定' })).toBeEnabled();
});
