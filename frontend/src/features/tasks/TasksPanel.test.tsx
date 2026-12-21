import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import type { Agent, AssistantTask, AssistantTaskRun, AssistantTaskSettings, ChatChannel, ChatGroup } from '../../types';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import { runA11yCheck } from '../../test/a11y';
import * as api from '../../api';
import { AUTO_SAVE_DELAY_MS } from '../../hooks/useSerializedAutoSave';
import { TasksPanel } from './TasksPanel';
import { formatTaskTime } from './taskPresentation';

vi.mock('../../api', () => ({
  listTasks: vi.fn(), taskSummary: vi.fn(), readTaskSettings: vi.fn(), updateTaskSettings: vi.fn(), listChannels: vi.fn(),
  readTask: vi.fn(), listTaskRuns: vi.fn(), readConversationMessages: vi.fn(), createTask: vi.fn(), updateTask: vi.fn(),
  deleteTask: vi.fn(), runTask: vi.fn(), cancelTaskRun: vi.fn(), listConversations: vi.fn(), listGroups: vi.fn(),
}));

const task: AssistantTask = {
  seq: 1, title: 'Prepare the lesson', notes: 'Bring the handouts', status: 'open', source: 'web',
  source_conversation_id: null, source_channel_id: null, due_at: null, remind_at: null,
  reminder_queued_at: null, executor_agent_id: 'agent-a', executor_group_id: null, default_instruction: '', completed_at: null,
  created_at: '2026-12-15T01:00:00Z', updated_at: '2026-12-15T01:00:00Z',
};
const settings: AssistantTaskSettings = {
  reminder_channel_ids: ['channel-family'], daily_digest_enabled: true, daily_digest_time: '21:30',
  last_digest_date: null,
};
const familyChannel: ChatChannel = {
  id: 'channel-family', kind: 'weixin', name: 'Family group', group_id: 'group-family', conversation_id: 'conversation-family',
  enabled: true, status: 'connected', last_error: null, connected: true, binding_valid: true,
  group_name: 'Family', conversation_title: 'Family chat', pending_messages: 0, failed_messages: 0,
  inbound_queue: { total: 0, items: [] }, qr_content: null, login_status: null, login_expires_at: null,
  binding_mode: null, auth_url: null, auth_status: null, verify_pin: false, last_received_at: null, last_sent_at: null,
};
const pausedChannel: ChatChannel = {
  ...familyChannel, id: 'channel-work', name: 'Work group', enabled: false, status: 'paused',
};
const run: AssistantTaskRun = {
  id: 'run-a', task_id: String(task.seq), agent_id: 'agent-a', group_id: null, conversation_id: 'conversation-a', status: 'running',
  instruction: '', output_preview: null, notify_channel_id: null, started_at: task.created_at, finished_at: null, error: null,
};
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((accept) => { resolve = accept; });
  return { promise, resolve };
}
const taskAgents: Agent[] = [
  { id: 'agent-a', name: 'Lesson planner', description: '', model_provider_id: '', model_id: '', avatar_icon: 'bot', avatar_color: '#047b3e', is_builtin: false, created_at: '2026-12-15T00:00:00Z', updated_at: '2026-12-15T00:00:00Z' },
  { id: 'agent-b', name: 'Reviewer', description: '', model_provider_id: '', model_id: '', avatar_icon: 'sparkles', avatar_color: '#2e69c7', is_builtin: false, created_at: '2026-12-15T00:00:00Z', updated_at: '2026-12-15T00:00:00Z' },
];
const chatGroup: ChatGroup = {
  id: 'group-a', name: 'Study group', coordinator_agent_id: 'agent-coordinator', member_ids: ['agent-a', 'agent-b'],
  created_at: '2026-12-15T00:00:00Z', updated_at: '2026-12-15T00:00:00Z',
};
function mount({ onManageChannels, agents = [], onOpenConversation = () => {} }: { onManageChannels?: () => void; agents?: Agent[]; onOpenConversation?: (scopeId: string, conversationId: string) => void } = {}) {
  return render(<I18nProvider><FeedbackProvider><TasksPanel agents={agents} onOpenMain={() => {}} onBackToList={() => {}} onOpenConversation={onOpenConversation} onManageChannels={onManageChannels} /></FeedbackProvider></I18nProvider>);
}
async function openTask() { fireEvent.click(await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' })); }
function sleep(ms: number) { return new Promise((resolve) => setTimeout(resolve, ms)); }

beforeEach(() => {
  vi.resetAllMocks();
  sessionStorage.clear();
  localStorage.setItem('weiagent-locale', 'en');
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.view === 'done' ? [] : [task]);
  vi.mocked(api.taskSummary).mockResolvedValue({ open: 1, done: 0, total: 1, today: 1, overdue: 0, due_today: 0, added_today: 1, completed_today: 0, next_due_at: null });
  vi.mocked(api.readTaskSettings).mockResolvedValue(settings);
  vi.mocked(api.updateTaskSettings).mockImplementation(async (payload) => ({ ...settings, ...payload }));
  vi.mocked(api.listChannels).mockResolvedValue([familyChannel, pausedChannel]);
  vi.mocked(api.listGroups).mockResolvedValue([]);
  vi.mocked(api.readTask).mockResolvedValue(task);
  vi.mocked(api.listTaskRuns).mockResolvedValue([]);
  vi.mocked(api.createTask).mockImplementation(async (payload) => ({ ...task, id: 'created-task', title: payload.title }));
  vi.mocked(api.updateTask).mockImplementation(async (_id, payload) => ({ ...task, ...payload, updated_at: '2026-12-15T02:00:00Z' }));
  vi.mocked(api.runTask).mockResolvedValue(run);
});


test('task views put All first, default to All, and show a count on every view', async () => {
  vi.mocked(api.taskSummary).mockResolvedValue({
    open: 5, done: 4, total: 9, today: 5, overdue: 1, due_today: 1,
    added_today: 2, completed_today: 1, next_due_at: null,
  });
  const { container } = mount();
  const main = container.querySelector('.main-pane') as HTMLElement;
  const tabs = await within(main).findAllByRole('tab');
  await waitFor(() => expect(tabs.map((tab) => tab.querySelector('.ui-tab-count')?.textContent)).toEqual(['9', '5', '5', '4']));
  expect(tabs.map((tab) => tab.querySelector('.ui-tab-label')?.textContent)).toEqual(['All', 'Today', 'Unfinished', 'Done']);
  expect(tabs.map((tab) => tab.getAttribute('aria-selected'))).toEqual(['true', 'false', 'false', 'false']);
  const header = main.querySelector<HTMLElement>('.tasks-page-header')!;
  expect(within(header).getByText('To-dos')).toHaveClass('pane-eyebrow');
  expect(within(header).getByRole('heading', { name: 'Capture and complete to-dos' })).toBeVisible();
  expect(within(header).getByText(/Jot down what needs doing/)).toBeVisible();
});

test('rows label due timestamps as due time', async () => {
  const due = new Date(Date.now() + 60 * 60 * 1000).toISOString();
  vi.mocked(api.listTasks).mockResolvedValue([{ ...task, due_at: due }]);
  mount();
  const row = await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' });
  expect(within(row).getByText(`Due: ${formatTaskTime(due, 'en')}`)).toBeVisible();
});

test('selecting a task view requests the matching server filter', async () => {
  mount();
  await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' });
  expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'all' }));
  for (const [label, view] of [['Today', 'today'], ['Unfinished', 'inbox'], ['Done', 'done'], ['All', 'all']] as const) {
    fireEvent.click(screen.getByRole('tab', { name: new RegExp(`^${label}`) }));
    await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view })));
  }
});

test('adding a task from Done clears search and returns to All', async () => {
  mount();
  fireEvent.click(await screen.findByRole('tab', { name: /Done/ }));
  await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'done' })));
  const search = screen.getByRole('textbox', { name: 'Search to-do titles or notes' });
  const input = screen.getByRole('textbox', { name: 'Jot down a to-do and press Enter' });
  fireEvent.change(search, { target: { value: 'keep' } });
  fireEvent.change(input, { target: { value: 'New follow-up' } });
  fireEvent.click(screen.getByRole('button', { name: 'Add' }));
  await waitFor(() => expect(api.createTask).toHaveBeenCalledWith({ title: 'New follow-up' }));
  await waitFor(() => expect(screen.getByRole('tab', { name: /All/ })).toHaveAttribute('aria-selected', 'true'));
  expect(search).toHaveValue('');
  expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'all' }));
});

test('summary failures hide stale counts and retry without blocking the task list', async () => {
  vi.mocked(api.taskSummary).mockRejectedValueOnce(new Error('summary offline'));
  mount();
  expect(await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' })).toBeVisible();
  const alert = await screen.findByRole('alert');
  expect(alert).toHaveTextContent('summary offline');
  expect(screen.getAllByRole('tab').every((tab) => tab.querySelector('.ui-tab-count') === null)).toBe(true);
  vi.mocked(api.taskSummary).mockResolvedValue({ open: 1, done: 0, total: 1, today: 1, overdue: 0, due_today: 0, added_today: 1, completed_today: 0, next_due_at: null });
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(screen.getByRole('tab', { name: /All/ }).querySelector('.ui-tab-count')?.textContent).toBe('1'));
});

test('settings stay in the context pane with multi-select channels and accessible controls', async () => {
  const { container } = mount();
  await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' });
  const sidebar = container.querySelector('.context-pane')!;
  expect(within(sidebar as HTMLElement).getByRole('checkbox', { name: 'Family group' })).toBeChecked();
  expect(within(sidebar as HTMLElement).getByRole('checkbox', { name: 'Work group' })).not.toBeChecked();
  expect(within(sidebar as HTMLElement).getByText('Paused')).toBeVisible();
  expect(within(sidebar as HTMLElement).getByText('1 selected')).toBeVisible();
  expect(within(sidebar as HTMLElement).getAllByRole('heading', { level: 3 }).map((heading) => heading.textContent)).toEqual([
    'Daily digest',
    'Reminder channels',
  ]);
  expect(within(sidebar as HTMLElement).queryByRole('checkbox', { name: /Timed reminders/ })).not.toBeInTheDocument();
  expect(within(sidebar as HTMLElement).queryByText(/Configure reminders|Deliver reminders|A daily summary/)).not.toBeInTheDocument();
  expect(within(sidebar as HTMLElement).queryByRole('tablist')).not.toBeInTheDocument();
  const main = container.querySelector('.main-pane')!;
  expect(within(main as HTMLElement).getByRole('tab', { name: /All/ })).toHaveAttribute('aria-selected', 'true');
  expect(within(main as HTMLElement).getByRole('textbox', { name: 'Jot down a to-do and press Enter' })).toBeVisible();
  expect(screen.getAllByRole('heading', { name: 'To-do settings' })).toHaveLength(1);
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
});

test('reminder channels auto-save without locking task creation and serialize rapid choices', async () => {
  const pending = deferred<AssistantTaskSettings>();
  vi.mocked(api.updateTaskSettings).mockReturnValueOnce(pending.promise);
  mount();
  const family = await screen.findByRole('checkbox', { name: 'Family group' });
  const work = screen.getByRole('checkbox', { name: 'Work group' });
  expect(family).toBeChecked();
  expect(work).not.toBeChecked();

  fireEvent.click(work);
  expect(work).toBeChecked();
  expect(api.updateTaskSettings).toHaveBeenCalledTimes(1);
  expect(api.updateTaskSettings).toHaveBeenCalledWith({ reminder_channel_ids: ['channel-family', 'channel-work'], daily_digest_enabled: true, daily_digest_time: '21:30' });
  expect(screen.getByRole('textbox', { name: 'Jot down a to-do and press Enter' })).toBeEnabled();

  fireEvent.click(family);
  expect(family).not.toBeChecked();
  expect(api.updateTaskSettings).toHaveBeenCalledTimes(1);
  await act(async () => pending.resolve({ ...settings, reminder_channel_ids: ['channel-family', 'channel-work'] }));
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenLastCalledWith({ reminder_channel_ids: ['channel-work'], daily_digest_enabled: true, daily_digest_time: '21:30' }));
});

test('digest time follows its switch and settings changes auto-save', async () => {
  mount();
  const digest = await screen.findByRole('checkbox', { name: 'Daily digest' });
  const time = screen.getByLabelText('Send time');
  expect(digest).toBeChecked();
  expect(time).toBeEnabled();

  fireEvent.change(time, { target: { value: '22:15' } });
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenCalledWith({ reminder_channel_ids: ['channel-family'], daily_digest_enabled: true, daily_digest_time: '22:15' }));

  fireEvent.change(time, { target: { value: '' } });
  expect(time).toHaveAttribute('aria-invalid', 'true');
  expect(screen.getByText('Choose a time for the daily digest.')).toBeVisible();
  expect(api.updateTaskSettings).toHaveBeenCalledTimes(1);

  fireEvent.click(digest);
  expect(time).toBeDisabled();
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenLastCalledWith({ reminder_channel_ids: ['channel-family'], daily_digest_enabled: false, daily_digest_time: '22:15' }));
  await waitFor(() => expect(time).toHaveValue('22:15'));
});

test('disabling daily digest disables reminder channels and keeps saved selections', async () => {
  mount();
  const digest = await screen.findByRole('checkbox', { name: 'Daily digest' });
  const family = screen.getByRole('checkbox', { name: 'Family group' });
  const work = screen.getByRole('checkbox', { name: 'Work group' });
  expect(digest).toBeChecked();
  expect(family).toBeEnabled();
  expect(work).toBeEnabled();

  fireEvent.click(digest);
  expect(digest).not.toBeChecked();
  expect(family).toBeDisabled();
  expect(work).toBeDisabled();
  expect(family).toBeChecked();
  expect(screen.getByText('1 selected')).toBeVisible();
  expect(screen.getByLabelText('Send time')).toBeDisabled();
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenLastCalledWith({
    reminder_channel_ids: ['channel-family'],
    daily_digest_enabled: false,
    daily_digest_time: '21:30',
  }));

  fireEvent.click(digest);
  expect(family).toBeEnabled();
  expect(work).toBeEnabled();
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenLastCalledWith({
    reminder_channel_ids: ['channel-family'],
    daily_digest_enabled: true,
    daily_digest_time: '21:30',
  }));
});

test('settings load and save failures are retryable without hiding the task list', async () => {
  vi.mocked(api.readTaskSettings).mockRejectedValueOnce(new Error('settings offline'));
  mount();
  expect(await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' })).toBeVisible();
  let alert = await screen.findByRole('alert');
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }));
  const family = await screen.findByRole('checkbox', { name: 'Family group' });
  expect(family).toBeChecked();

  vi.mocked(api.updateTaskSettings).mockRejectedValueOnce(new Error('save offline'));
  const work = screen.getByRole('checkbox', { name: 'Work group' });
  fireEvent.click(work);
  alert = await screen.findByRole('alert');
  expect(work).toBeChecked();
  expect(alert).toHaveTextContent('save offline');
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(api.updateTaskSettings).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(screen.queryByRole('alert')).not.toBeInTheDocument());
});

test('removed channel ids are ignored and an empty channel list links to channel settings', async () => {
  vi.mocked(api.readTaskSettings).mockResolvedValue({ ...settings, reminder_channel_ids: ['channel-family', 'removed-channel'] });
  const first = mount();
  expect(await screen.findByText('1 selected')).toBeVisible();
  expect(screen.queryByRole('checkbox', { name: 'removed-channel' })).not.toBeInTheDocument();
  first.unmount();

  vi.mocked(api.listChannels).mockResolvedValue([]);
  vi.mocked(api.readTaskSettings).mockResolvedValue({ ...settings, reminder_channel_ids: [] });
  const onManageChannels = vi.fn();
  const second = mount({ onManageChannels });
  expect(await screen.findByText('No channels yet')).toBeVisible();
  expect(screen.getByText('None')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Manage channels' }));
  expect(onManageChannels).toHaveBeenCalledTimes(1);
  expect((await runA11yCheck(second.container)).violations).toHaveLength(0);
});

test('old searches cannot replace a newer result', async () => {
  const old = deferred<AssistantTask[]>();
  vi.mocked(api.listTasks).mockImplementation(async (query) => {
    if (query?.search === 'old') return old.promise;
    if (query?.search === 'new') return [{ ...task, title: 'New result' }];
    return [task];
  });
  mount();
  await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' });
  const search = screen.getByRole('textbox', { name: 'Search to-do titles or notes' });
  fireEvent.change(search, { target: { value: 'old' } });
  await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ search: 'old' })));
  fireEvent.change(search, { target: { value: 'new' } });
  await screen.findByRole('button', { name: 'Open to-do: New result' });
  await act(async () => old.resolve([{ ...task, title: 'Old result' }]));
  expect(screen.getByRole('button', { name: 'Open to-do: New result' })).toBeVisible();
  expect(screen.queryByRole('button', { name: 'Open to-do: Old result' })).not.toBeInTheDocument();
});

test('empty search explains the result and offers clearing without changing the selected view', async () => {
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.search ? [] : [task]);
  mount();
  await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' });
  fireEvent.change(screen.getByRole('textbox', { name: 'Search to-do titles or notes' }), { target: { value: 'missing' } });
  expect(await screen.findByRole('heading', { name: 'No matching to-dos' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Clear search' }));
  expect(await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' })).toBeVisible();
  expect(screen.getByRole('tab', { name: /All/ })).toHaveAttribute('aria-selected', 'true');
});

test('load more fetches the next page and preserves earlier tasks', async () => {
  const firstPage = Array.from({ length: 100 }, (_, index) => ({ ...task, seq: index + 2, title: `Task ${index}` }));
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.offset ? [{ ...task, title: 'The next page' }] : firstPage);
  mount();
  fireEvent.click(await screen.findByRole('button', { name: 'Load more' }));
  expect(await screen.findByRole('button', { name: 'Open to-do: The next page' })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Open to-do: Task 0' })).toBeVisible();
  expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ offset: 100 }));
});

test('detail drafts survive polling, back navigation and reopening', async () => {
  mount();
  await openTask();
  await screen.findByRole('textbox', { name: /Title/ });
  fireEvent.change(screen.getByRole('textbox', { name: /Title/ }), { target: { value: 'Keep this draft' } });
  fireEvent.click(screen.getByRole('button', { name: 'Back to to-dos' }));
  await openTask();
  expect(screen.getByRole('textbox', { name: /Title/ })).toHaveValue('Keep this draft');
  const before = vi.mocked(api.readTask).mock.calls.length;
  vi.mocked(api.readTask).mockResolvedValue({ ...task, title: 'Changed remotely', updated_at: '2026-12-15T03:00:00Z' });
  await act(async () => document.dispatchEvent(new Event('visibilitychange')));
  await waitFor(() => expect(api.readTask).toHaveBeenCalledTimes(before + 1));
  expect(screen.getByRole('textbox', { name: /Title/ })).toHaveValue('Keep this draft');
});

test('detail header uses an icon back button and auto-saves edits with status in the header', async () => {
  mount({ agents: taskAgents });
  await openTask();
  const form = await screen.findByRole('form', { name: 'To-do details' });
  const runPanel = screen.getByRole('complementary', { name: 'Ask AI to execute' });
  await waitFor(() => expect(within(runPanel).getByRole('button', { name: 'Run with AI' })).toBeEnabled());
  const back = screen.getByRole('button', { name: 'Back to to-dos' });
  const header = back.closest('header');
  expect(header).not.toBeNull();
  expect(back.querySelector('svg')).not.toBeNull();
  expect(back).toHaveTextContent('');
  expect(within(header as HTMLElement).queryByRole('heading', { name: 'Prepare the lesson' })).not.toBeInTheDocument();
  expect(within(header as HTMLElement).queryByText('Prepare the lesson')).not.toBeInTheDocument();
  expect(within(form).getByRole('textbox', { name: /Title/ })).toHaveValue('Prepare the lesson');
  expect(screen.queryByRole('button', { name: 'Save' })).not.toBeInTheDocument();
  expect(screen.queryByRole('button', { name: 'Save and run' })).not.toBeInTheDocument();

  const title = within(form).getByRole('textbox', { name: /Title/ });
  const notes = within(form).getByRole('textbox', { name: 'Notes' });
  fireEvent.change(title, { target: { value: 'Prepare the revised lesson' } });
  fireEvent.change(notes, { target: { value: 'Bring colored handouts' } });
  expect(api.updateTask).not.toHaveBeenCalled();
  expect(within(header as HTMLElement).getByText('Waiting to save')).toBeVisible();

  await waitFor(() => expect(api.updateTask).toHaveBeenCalledWith(
    String(task.seq),
    expect.objectContaining({ title: 'Prepare the revised lesson', notes: 'Bring colored handouts' }),
  ), { timeout: 1500 });
  await waitFor(() => expect(within(header as HTMLElement).getByText('Auto saved')).toBeVisible());
  expect(within(form).getByRole('textbox', { name: /Title/ })).toHaveValue('Prepare the revised lesson');
});

test('detail keeps task editing and execution in separate top regions with full-width history below and saves execution settings before running', async () => {
  mount({ agents: taskAgents });
  await openTask();
  const form = await screen.findByRole('form', { name: 'To-do details' });
  const runPanel = screen.getByRole('complementary', { name: 'Ask AI to execute' });
  const runsCard = screen.getByRole('heading', { name: 'Runs' }).closest('section');
  expect(runsCard).not.toBeNull();
  expect(form.parentElement).toBe(runPanel.parentElement);
  expect(runsCard?.parentElement).toBe(form.parentElement);
  expect(form.parentElement).toHaveClass('task-detail-grid');
  expect(runsCard).toHaveClass('task-runs-card');
  expect(form.compareDocumentPosition(runPanel) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(runPanel.compareDocumentPosition(runsCard as Node) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(screen.getAllByRole('combobox', { name: 'Executor' })).toHaveLength(1);
  expect(screen.getAllByRole('textbox', { name: 'Execution instructions' })).toHaveLength(1);
  expect(within(form).queryByRole('combobox', { name: 'Executor' })).not.toBeInTheDocument();
  expect(within(form).queryByRole('textbox', { name: 'Execution instructions' })).not.toBeInTheDocument();
  const agentSelect = within(runPanel).getByRole('combobox', { name: 'Executor' });
  const instructions = within(runPanel).getByRole('textbox', { name: 'Execution instructions' });
  await waitFor(() => expect(within(runPanel).getByRole('button', { name: 'Run with AI' })).toBeEnabled());
  fireEvent.change(agentSelect, { target: { value: 'agent-b' } });
  fireEvent.change(instructions, { target: { value: 'Keep the summary short.' } });
  expect(screen.getByText('Waiting to save')).toBeVisible();
  fireEvent.click(within(runPanel).getByRole('button', { name: 'Run with AI' }));
  await waitFor(() => expect(api.runTask).toHaveBeenCalledWith(String(task.seq), { agent_id: 'agent-b' }));
  expect(api.updateTask).toHaveBeenCalledWith(String(task.seq), expect.objectContaining({
    executor_agent_id: 'agent-b',
    default_instruction: 'Keep the summary short.',
  }));
});

test('executor dropdown groups agents and group chats, saves and runs with a selected group', async () => {
  vi.mocked(api.listGroups).mockResolvedValue([chatGroup]);
  mount({ agents: taskAgents });
  await openTask();
  const runPanel = await screen.findByRole('complementary', { name: 'Ask AI to execute' });
  const select = within(runPanel).getByRole('combobox', { name: 'Executor' });
  await waitFor(() => expect(within(select).getByRole('option', { name: 'Study group' })).toBeInTheDocument());
  const optgroups = within(select).getAllByRole('group');
  expect(optgroups.map((group) => group.getAttribute('label'))).toEqual(['Agents', 'Group chats']);
  expect(within(optgroups[0]).getByRole('option', { name: 'Lesson planner' })).toBeInTheDocument();
  expect(within(optgroups[1]).getByRole('option', { name: 'Study group' })).toBeInTheDocument();

  fireEvent.change(select, { target: { value: 'group:group-a' } });
  await waitFor(() => expect(within(runPanel).getByRole('button', { name: 'Run with AI' })).toBeEnabled());
  fireEvent.click(within(runPanel).getByRole('button', { name: 'Run with AI' }));
  await waitFor(() => expect(api.runTask).toHaveBeenCalledWith(String(task.seq), { group_id: 'group-a' }));
  expect(api.updateTask).toHaveBeenCalledWith(String(task.seq), expect.objectContaining({
    executor_agent_id: null,
    executor_group_id: 'group-a',
  }));
});

test('group executor appears in task rows and run history, and opens the group conversation', async () => {
  const groupTask = { ...task, executor_agent_id: null, executor_group_id: 'group-a' };
  const groupRun: AssistantTaskRun = {
    ...run, id: 'run-group', agent_id: 'agent-coordinator', group_id: 'group-a',
    conversation_id: 'conversation-group', status: 'completed',
  };
  vi.mocked(api.listGroups).mockResolvedValue([chatGroup]);
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.view === 'done' ? [] : [groupTask]);
  vi.mocked(api.readTask).mockResolvedValue(groupTask);
  vi.mocked(api.listTaskRuns).mockResolvedValue([groupRun]);
  const onOpenConversation = vi.fn();
  mount({ agents: taskAgents, onOpenConversation });
  const rowButton = await screen.findByRole('button', { name: 'Open to-do: Prepare the lesson' });
  await waitFor(() => expect(rowButton).toHaveTextContent('Study group'));
  fireEvent.click(rowButton);
  const runEntry = (await screen.findByText('Completed')).closest('.task-run-entry') as HTMLElement;
  expect(within(runEntry).getByText('Study group')).toBeVisible();
  fireEvent.click(within(runEntry).getByRole('button', { name: 'Open run conversation' }));
  expect(onOpenConversation).toHaveBeenCalledWith('group:group-a', 'conversation-group');
});

test('run output opens as chat Markdown in a dismissible dialog without navigating', async () => {
  const user = userEvent.setup();
  const onOpenConversation = vi.fn();
  const output = '## Review\n\n**Ready**\n\n| Item | Status |\n| --- | --- |\n| Draft | Done |\n\n```js\nconst ok = true;\n```';
  vi.mocked(api.listTaskRuns).mockResolvedValue([
    { ...run, status: 'completed', output_preview: output },
    { ...run, id: 'second', status: 'failed', error: 'Message delivery failed' },
  ]);
  mount({ agents: taskAgents, onOpenConversation });
  await openTask();
  const [view, viewError] = await screen.findAllByRole('button', { name: 'View result' });
  expect(screen.queryByText(/Review|Message delivery failed/, { selector: '.task-run-entry *' })).toBeNull();
  await user.click(view);
  const dialog = await screen.findByRole('dialog', { name: 'Run result' });
  expect(await within(dialog).findByRole('heading', { name: 'Review' })).toBeVisible();
  expect(within(dialog).getByText('Ready', { selector: 'strong' })).toBeVisible();
  expect(within(dialog).getByRole('table')).toHaveTextContent('Draft');
  expect(dialog.querySelector('.message-markdown pre code')).toHaveTextContent('const ok = true;');
  expect(api.readConversationMessages).not.toHaveBeenCalled();
  await waitFor(() => expect(within(dialog).getByRole('button', { name: 'Close' })).toHaveFocus());
  await user.keyboard('{Escape}');
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(view).toHaveFocus();
  await user.click(viewError);
  const errorDialog = await screen.findByRole('dialog');
  expect(within(errorDialog).getByText('Message delivery failed')).toBeVisible();
  expect(within(errorDialog).queryByRole('table')).toBeNull();
  await user.click(within(errorDialog).getByRole('button', { name: 'Close' }));
  expect(screen.queryByRole('dialog')).toBeNull();
  expect(onOpenConversation).not.toHaveBeenCalled();
});

test('long results fetch the original reply on demand and ignore later follow-ups', async () => {
  const preview = '📌'.repeat(4000);
  const reply = {
    id: 'reply', agent_id: run.agent_id, conversation_id: run.conversation_id,
    created_at: run.started_at, role: 'assistant' as const, content: preview + '\n\n**Original ending**',
  };
  vi.mocked(api.listTaskRuns).mockResolvedValue([
    { ...run, status: 'completed', finished_at: '2026-12-15T01:01:00Z', output_preview: preview },
  ]);
  vi.mocked(api.readConversationMessages)
    .mockResolvedValueOnce({
      messages: [{ ...reply, id: 'later', created_at: '2026-12-15T02:00:00Z', content: preview + '\n\nLater reply' }],
      next_cursor: 'later', has_more: true,
    })
    .mockResolvedValueOnce({ messages: [reply], has_more: false });
  mount();
  await openTask();
  const view = await screen.findByRole('button', { name: 'View result' });
  expect(api.readConversationMessages).not.toHaveBeenCalled();
  fireEvent.click(view);
  const dialog = await screen.findByRole('dialog');
  expect(await within(dialog).findByText('Original ending', { selector: 'strong' })).toBeVisible();
  expect(api.readConversationMessages).toHaveBeenCalledWith(run.conversation_id, 'later');
  expect(dialog).not.toHaveTextContent('Later reply');
});

test('unavailable long results retain the saved preview and empty runs still link to chat', async () => {
  const preview = '## Saved\n\n'.padEnd(4000, 'a');
  vi.mocked(api.listTaskRuns).mockResolvedValue([
    { ...run, status: 'completed', output_preview: preview },
    { ...run, id: 'empty' },
  ]);
  vi.mocked(api.readConversationMessages).mockRejectedValue(new Error('offline'));
  mount();
  await openTask();
  const [view, empty] = await screen.findAllByRole('button', { name: 'View result' });
  expect(empty).toBeDisabled();
  expect(screen.getAllByRole('button', { name: 'Open run conversation' })[1]).toBeEnabled();
  fireEvent.click(view);
  const dialog = await screen.findByRole('dialog');
  expect(await within(dialog).findByText(/Showing the saved preview/)).toBeVisible();
  expect(await within(dialog).findByRole('heading', { name: 'Saved' })).toBeVisible();
});

test('detail requires an execution agent before running', async () => {
  const unassigned = { ...task, executor_agent_id: null };
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.view === 'done' ? [] : [unassigned]);
  vi.mocked(api.readTask).mockResolvedValue(unassigned);
  mount({ agents: taskAgents });
  await openTask();
  const runPanel = await screen.findByRole('complementary', { name: 'Ask AI to execute' });
  expect(within(runPanel).getByText('Choose an agent or group before running.')).toBeVisible();
  const execute = within(runPanel).getByRole('button', { name: 'Run with AI' });
  await waitFor(() => expect(execute).toBeDisabled());
  fireEvent.change(within(runPanel).getByRole('combobox', { name: 'Executor' }), { target: { value: 'agent-a' } });
  await waitFor(() => expect(within(runPanel).getByRole('button', { name: 'Run with AI' })).toBeEnabled());
});

test('detail header keeps completion status and creation time without internal metadata', async () => {
  mount({ agents: taskAgents });
  await openTask();
  const header = screen.getByRole('button', { name: 'Back to to-dos' }).closest('header')!;
  const meta = header.querySelector<HTMLElement>('.task-detail-meta')!;
  expect(within(meta).getByText('Unfinished')).toHaveClass('task-status');
  expect(within(meta).getByText(`Created ${formatTaskTime(task.created_at, 'en')}`)).toBeVisible();
  expect(meta).not.toHaveTextContent('abc123');
  expect(meta).not.toHaveTextContent('Source');
});

test('detail view has no structural accessibility violations', async () => {
  const { container } = mount({ agents: taskAgents });
  await openTask();
  await screen.findByRole('form', { name: 'To-do details' });
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
});

test('dirty edits are saved before running, while double clicks still produce only one execution', async () => {
  const order: string[] = [];
  vi.mocked(api.updateTask).mockImplementation(async (_id, payload) => { order.push('save'); return { ...task, ...payload }; });
  vi.mocked(api.runTask).mockImplementation(async () => { order.push('run'); return run; });
  mount();
  await openTask();
  const input = screen.getByRole('textbox', { name: /Title/ });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run with AI' })).toBeEnabled());
  fireEvent.change(input, { target: { value: 'Updated task' } });
  const execute = screen.getByRole('button', { name: 'Run with AI' });
  fireEvent.click(execute); fireEvent.click(execute);
  await waitFor(() => expect(order).toEqual(['save', 'run']));
  expect(api.updateTask).toHaveBeenCalledWith(String(task.seq), expect.objectContaining({ title: 'Updated task' }));
});

test('failed saves never start execution and keep the draft', async () => {
  vi.mocked(api.updateTask).mockRejectedValueOnce(new Error('save offline'));
  mount();
  await openTask();
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run with AI' })).toBeEnabled());
  const title = screen.getByRole('textbox', { name: /Title/ });
  fireEvent.change(title, { target: { value: 'My unsaved task' } });
  fireEvent.click(screen.getByRole('button', { name: 'Run with AI' }));
  expect(await screen.findByText('save offline')).toBeVisible();
  expect(screen.getByText('Auto save failed; retrying')).toBeVisible();
  expect(api.runTask).not.toHaveBeenCalled();
  expect(title).toHaveValue('My unsaved task');
  const header = screen.getByRole('button', { name: 'Back to to-dos' }).closest('header')!;
  fireEvent.click(within(header).getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(within(header).getByText('Auto saved')).toBeVisible());
  expect(api.runTask).not.toHaveBeenCalled();
});

test('run-history errors expose retry and do not claim an empty history', async () => {
  vi.mocked(api.listTaskRuns).mockRejectedValue(new Error('history offline'));
  mount();
  await openTask();
  expect(await screen.findByText('history offline')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Mark done' })).toBeEnabled();
  expect(screen.queryByText('No runs yet.')).not.toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Run with AI' })).toBeDisabled();
  vi.mocked(api.listTaskRuns).mockResolvedValue([]);
  fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run with AI' })).toBeEnabled());
});

test('completed tasks can reopen', async () => {
  vi.mocked(api.listTasks).mockResolvedValue([{ ...task, status: 'done' }]);
  vi.mocked(api.readTask).mockResolvedValue({ ...task, status: 'done' });
  mount();
  await openTask();
  const header = screen.getByRole('button', { name: 'Back to to-dos' }).closest('header')!;
  expect(within(header).getByText('Done')).toHaveClass('task-status');
  const reopen = await screen.findByRole('button', { name: 'Reopen' });
  await waitFor(() => expect(reopen).toBeEnabled());
  fireEvent.click(reopen);
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledWith(String(task.seq), { status: 'open' }));
  await waitFor(() => expect(within(header).getByText('Unfinished')).toHaveClass('task-status'));
});

test('delete requires confirmation and cancellation leaves the task intact', async () => {
  const user = userEvent.setup();
  mount();
  await openTask();
  await waitFor(() => expect(screen.getByRole('button', { name: 'Delete' })).toBeEnabled());
  await user.click(screen.getByRole('button', { name: 'Delete' }));
  const dialog = await screen.findByRole('alertdialog');
  await user.click(within(dialog).getAllByRole('button', { name: 'Cancel' }).at(-1)!);
  expect(api.deleteTask).not.toHaveBeenCalled();
});


test('manual completion while history is loading keeps the result and the new status', async () => {
  const history = deferred<AssistantTaskRun[]>();
  vi.mocked(api.listTaskRuns).mockReturnValueOnce(history.promise);
  mount();
  await openTask();
  fireEvent.click(screen.getByRole('button', { name: 'Mark done' }));
  expect(await screen.findByRole('button', { name: 'Reopen' })).toBeVisible();
  await act(async () => history.resolve([{ ...run, status: 'failed' }]));
  expect(screen.getByText('Failed', { selector: '.task-status' })).toBeVisible();
  expect(screen.getByText('Done', { selector: '.task-status' })).toBeVisible();
});

test('a running execution allows manual completion and cancellation but blocks deletion', async () => {
  vi.mocked(api.listTaskRuns).mockResolvedValueOnce([]).mockResolvedValue([run]);
  vi.mocked(api.cancelTaskRun).mockResolvedValue({ ...run, status: 'cancelled' });
  mount();
  await openTask();
  const execute = screen.getByRole('button', { name: 'Run with AI' });
  await waitFor(() => expect(execute).toBeEnabled());
  fireEvent.click(execute);
  const cancel = await screen.findByRole('button', { name: 'Cancel run' });
  expect(api.updateTask).not.toHaveBeenCalled();
  expect(screen.getByText('Unfinished', { selector: '.task-status' })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Delete' })).toBeDisabled();
  fireEvent.click(screen.getByRole('button', { name: 'Mark done' }));
  await waitFor(() => expect(cancel).toBeEnabled());
  expect(screen.getByText('Done', { selector: '.task-status' })).toBeVisible();
  vi.mocked(api.listTaskRuns).mockResolvedValue([{ ...run, status: 'cancelled' }]);
  fireEvent.click(cancel);
  await waitFor(() => expect(api.cancelTaskRun).toHaveBeenCalledWith(String(task.seq), run.id));
  expect(await screen.findByText('Cancelled')).toBeVisible();
  expect(screen.getByText('Done', { selector: '.task-status' })).toBeVisible();
  expect(api.updateTask).toHaveBeenCalledTimes(1);
});

test('a blank title cannot be saved automatically', async () => {
  mount();
  await openTask();
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run with AI' })).toBeEnabled());
  fireEvent.change(screen.getByRole('textbox', { name: /Title/ }), { target: { value: '  ' } });
  expect(screen.getByText('Enter a title of up to 200 characters.')).toBeVisible();
  expect(screen.getByText('Complete the required fields to save')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Run with AI' })).toBeDisabled();
  expect(screen.queryByRole('button', { name: 'Save' })).not.toBeInTheDocument();
  await act(async () => { await sleep(AUTO_SAVE_DELAY_MS + 150); });
  expect(api.updateTask).not.toHaveBeenCalled();
});


test('a completed execution leaves the task unfinished until the user marks it done', async () => {
  vi.mocked(api.listTaskRuns).mockResolvedValue([{ ...run, status: 'completed' }]);
  mount();
  await openTask();
  const complete = screen.getByRole('button', { name: 'Mark done' });
  await waitFor(() => expect(complete).toBeEnabled());
  expect(await screen.findByText('Completed')).toBeVisible();
  expect(screen.getByText('Unfinished', { selector: '.task-status' })).toBeVisible();
  fireEvent.click(complete);
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledWith(String(task.seq), { status: 'done' }));
});
