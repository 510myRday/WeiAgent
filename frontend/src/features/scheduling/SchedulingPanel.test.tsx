import { fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import type { Agent, ChatChannel, ChatGroup, ScheduledTask } from '../../types';
import * as api from '../../api';
import { SchedulingPanel } from './SchedulingPanel';

vi.mock('../../api', () => ({
  createScheduledTask: vi.fn(), deleteHeartbeat: vi.fn(), deleteScheduledTask: vi.fn(),
  listChannels: vi.fn(), listConversations: vi.fn(), listGroups: vi.fn(), listHeartbeats: vi.fn(), listHeartbeatExecutions: vi.fn(),
  listScheduledTaskExecutions: vi.fn(), listScheduledTasks: vi.fn(), runHeartbeat: vi.fn(),
  runScheduledTask: vi.fn(), setHeartbeat: vi.fn(), setHeartbeatEnabled: vi.fn(),
  setScheduledTaskEnabled: vi.fn(), updateScheduledTask: vi.fn(),
}));

const task: ScheduledTask = {
  id: 'task-a', agent_id: 'agent-a', prompt: 'Original task', schedule_expr: '0 9 * * *', timezone_offset: '+08:00',
  enabled: false, notify_channel_id: null, source_conversation_id: null, next_run_at: '2099-01-01T01:00:00Z',
  last_run_at: null, last_status: null, last_error: null, active_execution_id: null,
  latest_execution_conversation_id: null, created_at: '', updated_at: '',
};
const agent: Agent = {
  id: task.agent_id, name: 'Analyst', description: '', model_provider_id: '', model_id: '',
  avatar_icon: 'bot', avatar_color: '', is_builtin: false, created_at: '', updated_at: '',
};
const group: ChatGroup = {
  id: 'team', name: 'Review team', coordinator_agent_id: 'coordinator', member_ids: [agent.id],
  created_at: '', updated_at: '',
};
const channel: ChatChannel = {
  id: 'channel-a', kind: 'weixin', name: 'Personal', group_id: group.id, conversation_id: 'chat',
  enabled: true, status: 'connected', last_error: null, connected: true, binding_valid: true,
  group_name: group.name, conversation_title: 'Chat', pending_messages: 0, failed_messages: 0,
  inbound_queue: { total: 0, items: [] }, qr_content: null, login_status: null, login_expires_at: null,
  binding_mode: null, auth_url: null, auth_status: null, verify_pin: false, last_received_at: null, last_sent_at: null,
};
function mount(onOpenConversation = vi.fn()) {
  return render(<I18nProvider><FeedbackProvider><SchedulingPanel agents={[agent]} providers={[]} onOpenMain={() => {}} onBackToList={() => {}} onOpenConversation={onOpenConversation} /></FeedbackProvider></I18nProvider>);
}
beforeEach(() => {
  vi.clearAllMocks(); sessionStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  vi.mocked(api.listScheduledTasks).mockResolvedValue([task]);
  vi.mocked(api.listGroups).mockResolvedValue([group]);
  vi.mocked(api.listChannels).mockResolvedValue([
    channel, { ...channel, id: 'channel-b', name: 'Work', enabled: false, status: 'paused' },
  ]);
  vi.mocked(api.listHeartbeats).mockResolvedValue([]);
  vi.mocked(api.listScheduledTaskExecutions).mockResolvedValue([]);
  vi.mocked(api.runScheduledTask).mockResolvedValue(task);
});

test('the executor picker groups agents and group chats and saves only the selected group', async () => {
  vi.mocked(api.createScheduledTask).mockResolvedValue({ ...task, group_id: group.id, agent_id: group.coordinator_agent_id });
  mount();
  await screen.findByRole('button', { name: /Original task/ });
  fireEvent.click(screen.getByRole('button', { name: 'New scheduled task' }));
  expect(screen.queryByRole('button', { name: 'Discard draft' })).toBeNull();
  const select = screen.getByRole('combobox', { name: /Executor/ });
  expect(within(select).getByRole('group', { name: 'Agents' })).toHaveTextContent(agent.name);
  expect(within(select).getByRole('group', { name: 'Agent groups' })).toHaveTextContent(group.name);
  fireEvent.change(select, { target: { value: 'group:team' } });
  fireEvent.change(screen.getByLabelText(/What should it do/), { target: { value: 'Prepare review' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
  await waitFor(() => expect(api.createScheduledTask).toHaveBeenCalledWith({
    group_id: group.id, prompt: 'Prepare review', schedule: '0 9 * * *', timezone_offset: '+08:00',
  }));
  expect(screen.getByRole('combobox', { name: /Executor/ })).toHaveValue('group:team');
});

test('changing a group schedule to an agent keeps history linked to the original group', async () => {
  const open = vi.fn();
  vi.mocked(api.listScheduledTasks).mockResolvedValue([{ ...task, group_id: group.id, agent_id: group.coordinator_agent_id }]);
  vi.mocked(api.updateScheduledTask).mockResolvedValue(task);
  vi.mocked(api.listScheduledTaskExecutions).mockResolvedValue([{
    id: 'run', task_id: task.id, agent_id: group.coordinator_agent_id, group_id: group.id,
    conversation_id: 'old-chat', scheduled_at: '', started_at: null, finished_at: null, status: 'completed', error: null,
  }]);
  mount(open);
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  const select = screen.getByRole('combobox', { name: /Executor/ });
  expect(select).toHaveValue('group:team');
  fireEvent.change(select, { target: { value: agent.id } });
  fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
  await waitFor(() => expect(screen.queryByRole('button', { name: 'Save changes' })).toBeNull());
  expect(api.updateScheduledTask).toHaveBeenCalledWith(task.id, {
    agent_id: agent.id, prompt: task.prompt, schedule: task.schedule_expr, timezone_offset: task.timezone_offset,
  });
  fireEvent.click(await screen.findByRole('button', { name: 'Open conversation' }));
  expect(open).toHaveBeenCalledWith('group:team', 'old-chat');
});

test('a missing group never falls back to its coordinator', async () => {
  vi.mocked(api.listGroups).mockResolvedValue([]);
  vi.mocked(api.listScheduledTasks).mockResolvedValue([{ ...task, group_id: 'deleted' }]);
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  expect(screen.getByRole('combobox', { name: /Executor/ })).toHaveValue('group:deleted');
  expect(screen.getByRole('option', { name: 'No agent groups yet' })).toBeDisabled();
});

test('monthly dates share one time and save as a sorted list with at least one day', async () => {
  vi.mocked(api.updateScheduledTask).mockResolvedValue({ ...task, schedule_expr: '5 18 15,31 * *' });
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  fireEvent.change(screen.getByRole('combobox', { name: 'Frequency' }), { target: { value: 'monthly' } });
  const day = (value: number) => screen.getByRole('button', { name: String(value) });
  expect(day(1)).toHaveAttribute('aria-pressed', 'true');
  fireEvent.click(day(1));
  expect(screen.getByText('Monthly on 1 at 09:00 · UTC+08:00')).toBeVisible();
  fireEvent.click(day(31));
  fireEvent.click(day(15));
  fireEvent.click(day(1));
  fireEvent.change(screen.getByLabelText('Time*'), { target: { value: '18:05' } });
  expect(screen.getByText('Monthly on 15, 31 at 18:05 · UTC+08:00')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
  await waitFor(() => expect(api.updateScheduledTask).toHaveBeenCalledWith(task.id, expect.objectContaining({
    schedule: '5 18 15,31 * *', timezone_offset: '+08:00',
  })));
});

test('opening a monthly task restores its dates and switching to weekly clears them', async () => {
  vi.mocked(api.listScheduledTasks).mockResolvedValue([task, {
    ...task, id: 'task-b', prompt: 'Monthly report', schedule_expr: '30 7 1,29,31 * *',
  }]);
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  const setFrequency = (value: string) => fireEvent.change(screen.getByRole('combobox', { name: 'Frequency' }), { target: { value } });
  setFrequency('custom');
  fireEvent.click(screen.getByRole('button', { name: /Monthly report/ }));
  expect(screen.getByRole('combobox', { name: 'Frequency' })).toHaveValue('monthly');
  expect(screen.getByLabelText('Time*')).toHaveValue('07:30');
  expect(screen.getAllByRole('button', { pressed: true }).map((button) => button.textContent)).toEqual(['1', '29', '31']);
  setFrequency('custom');
  expect(screen.getByRole('textbox', { name: 'Run time' })).toHaveValue('30 7 1,29,31 * *');
  setFrequency('monthly');
  expect(screen.getByText('Monthly on 1, 29, 31 at 07:30 · UTC+08:00')).toBeVisible();
  setFrequency('weekly');
  expect(screen.getByRole('combobox', { name: 'Day of week' })).toHaveValue('1');
  setFrequency('custom');
  expect(screen.getByRole('textbox', { name: 'Run time' })).toHaveValue('30 7 * * 1');
});

test.each(['0 9 1,15 * 1', '0 9 1-5 * *', '0 9 1,32 * *'])('keeps %s in the advanced editor', async (schedule_expr) => {
  vi.mocked(api.listScheduledTasks).mockResolvedValue([{ ...task, schedule_expr }]);
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  expect(screen.getByRole('combobox', { name: 'Frequency' })).toHaveValue('custom');
  expect(screen.getByRole('textbox', { name: 'Run time' })).toHaveValue(schedule_expr);
});

test('dirty task edits are saved before running and double clicks cannot run twice', async () => {
  const order: string[] = [];
  vi.mocked(api.updateScheduledTask).mockImplementation(async (_id, payload) => {
    order.push('save');
    await new Promise((resolve) => setTimeout(resolve, 10));
    return { ...task, prompt: payload.prompt ?? '' };
  });
  vi.mocked(api.runScheduledTask).mockImplementation(async () => { order.push('run'); return task; });
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  fireEvent.change(screen.getByRole('textbox', { name: 'What should it do?' }), { target: { value: 'Updated task' } });
  const run = screen.getByRole('button', { name: 'Save and run' });
  fireEvent.click(run); fireEvent.click(run);
  await waitFor(() => expect(order).toEqual(['save', 'run']));
  expect(api.updateScheduledTask).toHaveBeenCalledWith(task.id, expect.objectContaining({ prompt: 'Updated task' }));
});

test('task input survives leaving and reopening the panel', async () => {
  const first = mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  const input = screen.getByRole('textbox', { name: 'What should it do?' });
  fireEvent.change(input, { target: { value: 'Keep this draft' } });
  first.unmount();
  mount();
  await waitFor(() => expect(screen.getByRole('textbox', { name: 'What should it do?' })).toHaveValue('Keep this draft'));
});

test('schedule history loads only ten executions at first and resets on selection change', async () => {
  vi.mocked(api.listScheduledTasks).mockResolvedValue([task, { ...task, id: 'other', prompt: 'Other task' }]);
  const rows = Array.from({ length: 11 }, (_, i) => ({
    id: String(i), task_id: task.id, conversation_id: 'chat', scheduled_at: task.next_run_at,
    started_at: null, finished_at: null, status: 'completed', error: null,
  }));
  vi.mocked(api.listScheduledTaskExecutions).mockImplementation(async (_, limit, before) => before ? rows.slice(10) : rows.slice(0, limit));
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  const arrow = await screen.findByRole('button', { name: 'Load older runs' });
  expect(screen.getAllByRole('article')).toHaveLength(10);
  fireEvent.click(arrow);
  await waitFor(() => expect(screen.getAllByRole('article')).toHaveLength(11));
  expect(arrow).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: /Other task/ }));
  await screen.findByRole('button', { name: 'Load older runs' });
  expect(screen.getAllByRole('article')).toHaveLength(10);
});

test('execution history failures have a retry instead of an empty history claim', async () => {
  vi.mocked(api.listScheduledTaskExecutions).mockRejectedValue(new Error('offline'));
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  expect(await screen.findByRole('button', { name: 'Retry' })).toBeVisible();
});

test('a new schedule can send results to one available channel', async () => {
  vi.mocked(api.createScheduledTask).mockResolvedValue({ ...task, notify_channel_id: channel.id });
  mount();
  await screen.findByRole('button', { name: /Original task/ });
  fireEvent.click(screen.getByRole('button', { name: 'New scheduled task' }));
  const select = screen.getByLabelText('Notification channel');
  expect(select).toHaveValue('');
  expect(within(select).getByRole('option', { name: /Work/ })).toBeDisabled();
  fireEvent.change(select, { target: { value: channel.id } });
  fireEvent.change(screen.getByLabelText(/What should it do/), { target: { value: 'Prepare review' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
  await waitFor(() => expect(api.createScheduledTask).toHaveBeenCalledWith(expect.objectContaining({
    agent_id: agent.id, notify_channel_id: channel.id,
  })));
  expect(screen.getByLabelText('Notification channel')).toHaveValue(channel.id);
});

test('changing just the channel is saved before running and can be cleared', async () => {
  const saved = { ...task, notify_channel_id: channel.id };
  vi.mocked(api.updateScheduledTask).mockResolvedValueOnce(saved).mockResolvedValueOnce(task);
  vi.mocked(api.runScheduledTask).mockResolvedValue(saved);
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  const select = screen.getByLabelText('Notification channel');
  fireEvent.change(select, { target: { value: channel.id } });
  fireEvent.click(screen.getByRole('button', { name: 'Save and run' }));
  await waitFor(() => expect(api.runScheduledTask).toHaveBeenCalledWith(task.id));
  expect(api.updateScheduledTask).toHaveBeenCalledWith(task.id, expect.objectContaining({ notify_channel_id: channel.id }));
  expect(api.updateScheduledTask).toHaveBeenCalledBefore(vi.mocked(api.runScheduledTask));
  expect(select).toHaveValue(channel.id);
  fireEvent.change(select, { target: { value: '' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
  await waitFor(() => expect(api.updateScheduledTask).toHaveBeenLastCalledWith(task.id, expect.objectContaining({ notify_channel_id: null })));
});

test('channel load errors preserve a saved destination and allow unrelated edits', async () => {
  const saved = { ...task, notify_channel_id: channel.id };
  vi.mocked(api.listScheduledTasks).mockResolvedValue([saved]);
  vi.mocked(api.listChannels).mockRejectedValue(new Error('offline'));
  vi.mocked(api.updateScheduledTask).mockResolvedValue({ ...saved, prompt: 'Changed' });
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  expect(screen.getByLabelText('Notification channel')).toHaveValue(channel.id);
  fireEvent.change(screen.getByLabelText(/What should it do/), { target: { value: 'Changed' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save changes' }));
  await waitFor(() => expect(api.updateScheduledTask).toHaveBeenCalledTimes(1));
  expect(vi.mocked(api.updateScheduledTask).mock.calls[0][1]).not.toHaveProperty('notify_channel_id');
});
