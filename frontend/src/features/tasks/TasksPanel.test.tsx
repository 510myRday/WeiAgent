import { useState } from 'react';
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';
import type { Agent, AssistantTask, AssistantTaskRun, ChatChannel, ChatGroup, TaskWorkspaceView } from '../../types';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import { runA11yCheck } from '../../test/a11y';
import * as api from '../../api';
import { AUTO_SAVE_DELAY_MS } from '../../hooks/useSerializedAutoSave';
import { MemosPanel, TasksPanel } from './TasksPanel';
import { formatTaskTime, toLocalInput } from './taskPresentation';

vi.mock('../../api', () => ({
  listMemoGroups: vi.fn(), saveMemoGroup: vi.fn(), deleteMemoGroup: vi.fn(), reorderMemoGroups: vi.fn(),
  listQuickNotes: vi.fn(), readQuickNote: vi.fn(), saveQuickNote: vi.fn(), deleteQuickNote: vi.fn(),
  listTasks: vi.fn(), taskSummary: vi.fn(), listChannels: vi.fn(),
  readTask: vi.fn(), listTaskRuns: vi.fn(), readConversationMessages: vi.fn(), createTask: vi.fn(), updateTask: vi.fn(),
  deleteTask: vi.fn(), runTask: vi.fn(), cancelTaskRun: vi.fn(), listConversations: vi.fn(), listGroups: vi.fn(),
}));

const task: AssistantTask = {
  seq: 1, title: 'Prepare the lesson', notes: 'Bring the handouts', status: 'open', source: 'web',
  source_conversation_id: null, source_channel_id: null, executor_agent_id: 'agent-a', executor_group_id: null, default_instruction: '', completed_at: null,
  created_at: '2026-12-15T01:00:00Z', updated_at: '2026-12-15T01:00:00Z',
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
function mount({ initialView = 'manual', agents = [], onOpenConversation = () => {} }: { initialView?: TaskWorkspaceView; agents?: Agent[]; onOpenConversation?: (scopeId: string, conversationId: string) => void } = {}) {
  function Page() {
    const [view, setView] = useState(initialView);
    const Panel = initialView === 'notes' ? MemosPanel : TasksPanel;
    return <Panel view={view} onViewChange={setView} agents={agents} onOpenMain={() => {}} onBackToList={() => {}} onOpenConversation={onOpenConversation} />;
  }
  return render(<I18nProvider><FeedbackProvider><Page /></FeedbackProvider></I18nProvider>);
}
async function openTask() { fireEvent.click(await screen.findByRole('button', { name: 'Open task: Prepare the lesson' })); }
function sleep(ms: number) { return new Promise((resolve) => setTimeout(resolve, ms)); }

beforeEach(() => {
  vi.resetAllMocks();
  sessionStorage.clear();
  localStorage.setItem('weiagent-locale', 'en');
  vi.mocked(api.listTasks).mockResolvedValue([task]);
  vi.mocked(api.taskSummary).mockResolvedValue({ manual: 1, scheduled: 0, automatic: 0, total: 1, today: 1, added_today: 1 });
  vi.mocked(api.listMemoGroups).mockResolvedValue({ groups: [], ungrouped: 1 });
  vi.mocked(api.listQuickNotes).mockResolvedValue([]);
  vi.mocked(api.listChannels).mockResolvedValue([familyChannel, pausedChannel]);
  vi.mocked(api.listGroups).mockResolvedValue([]);
  vi.mocked(api.listConversations).mockResolvedValue([]);
  vi.mocked(api.readTask).mockResolvedValue(task);
  vi.mocked(api.listTaskRuns).mockResolvedValue([]);
  vi.mocked(api.createTask).mockImplementation(async (payload) => ({ ...task, id: 'created-task', title: payload.title }));
  vi.mocked(api.updateTask).mockImplementation(async (_id, payload) => ({ ...task, ...payload, updated_at: '2026-12-15T02:00:00Z' }));
  vi.mocked(api.runTask).mockResolvedValue(run);
});


function useScheduled() {
  const scheduled: AssistantTask = { ...task, schedule: {
    rule: { kind: 'interval', seconds: 600 }, conversation_id: null, notify_channel_id: null,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([scheduled]);
  vi.mocked(api.readTask).mockResolvedValue(scheduled);
}

const note = {
  id: 'memo-a', group_id: null, title: 'Field notes', content: 'First line\nSecond line', version: 1,
  created_at: task.created_at, updated_at: task.updated_at,
};

test('Tasks opens on manual runs and offers only execution groups', async () => {
  const { container } = mount();
  const nav = within(screen.getByRole('navigation', { name: 'Task filters' }));
  expect(nav.getByRole('button', { name: /^Manual runs/, expanded: true })).toBeVisible();
  expect(nav.getByRole('button', { name: /^Automatic runs/, expanded: false })).toBeVisible();
  expect(nav.getByRole('button', { name: 'All manual tasks', pressed: true })).toBeVisible();
  expect(nav.queryByRole('button', { name: /All tasks|Today’s tasks|Memos/ })).toBeNull();
  await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'manual' })));
  expect(api.listMemoGroups).not.toHaveBeenCalled();
  expect(api.listQuickNotes).not.toHaveBeenCalled();
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
  await openTask();
  expect(await screen.findByRole('form', { name: 'Task details' })).toBeVisible();
});

test('Memos opens on grouped notes and only searches the selected group', async () => {
  vi.mocked(api.listMemoGroups).mockResolvedValue({ groups: [{ id: 'g', name: 'Reading', count: 1 }], ungrouped: 0 });
  vi.mocked(api.listQuickNotes).mockResolvedValue([{ ...note, group_id: 'g' }]);
  const { container } = mount({ initialView: 'notes' });
  const nav = within(screen.getByRole('navigation'));
  expect(nav.getAllByRole('button', { expanded: true })[0]).toHaveAccessibleName('Memos');
  expect(nav.getByRole('button', { name: 'All memos', pressed: true })).toBeVisible();
  expect(nav.queryByRole('button', { name: /To-dos|Unfinished|Done/ })).toBeNull();
  const header = screen.getByRole('heading', { name: 'Memos' }).closest('header')!;
  const description = header.querySelector('.pane-title-block p')!;
  expect(description).toHaveTextContent('Notes, references and reminders');
  fireEvent.click(within(header).getByRole('button', { name: 'List view' }));
  fireEvent.click(await nav.findByRole('button', { name: 'Reading' }));
  expect(description).toHaveTextContent(/^Reading$/);
  expect(within(header).getByRole('button', { name: 'List view', pressed: true })).toBeVisible();
  fireEvent.click(within(header).getByRole('button', { name: 'Grid view' }));
  expect(await screen.findByRole('button', { name: 'Open memo: Field notes' })).toBeVisible();
  expect(screen.queryByRole('checkbox')).toBeNull();
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
  vi.mocked(api.listQuickNotes).mockResolvedValue([]);
  fireEvent.change(screen.getByLabelText('Search memo titles or text'), { target: { value: 'report' } });
  await waitFor(() => expect(api.listQuickNotes).toHaveBeenLastCalledWith('report', 0, 25, 'g'));
  fireEvent.click(nav.getByRole('button', { name: 'Ungrouped' }));
  expect(description).toHaveTextContent(/^Ungrouped$/);
  await waitFor(() => expect(api.listQuickNotes).toHaveBeenLastCalledWith('report', 0, 25, 'ungrouped'));
  fireEvent.click(nav.getByRole('button', { name: 'All memos' }));
  expect(description).toHaveTextContent('Notes, references and reminders');
  expect(api.listTasks).not.toHaveBeenCalled();
  expect(api.taskSummary).not.toHaveBeenCalled();
  expect(nav.queryByRole('button', { name: /Manual runs|Automatic runs/ })).toBeNull();
});

test('custom memo groups support keyboard sorting and roll back failed writes', async () => {
  const groups = ['Work', 'Ideas', 'Notes'].map(name => ({ id: name, name, count: 1 }));
  vi.mocked(api.listMemoGroups).mockResolvedValue({ groups, ungrouped: 0 });
  vi.mocked(api.reorderMemoGroups).mockRejectedValueOnce(new Error('offline'));
  mount({ initialView: 'notes' });
  const work = await screen.findByRole('button', { name: 'Work' });
  const names = () => within(work.parentElement!).getAllByRole('button').map(el => el.getAttribute('aria-label'));
  fireEvent.click(work);
  fireEvent.keyDown(work, { key: 'ArrowUp', altKey: true });
  expect(api.reorderMemoGroups).not.toHaveBeenCalled();
  fireEvent.keyDown(work, { key: 'ArrowDown', altKey: true });
  expect(names()).toEqual(['All memos', 'Ungrouped', 'Ideas', 'Work', 'Notes']);
  expect(api.reorderMemoGroups).toHaveBeenCalledWith(['Ideas', 'Work', 'Notes']);
  await screen.findByText(/Could not save the group order/);
  expect(names()).toEqual(['All memos', 'Ungrouped', 'Work', 'Ideas', 'Notes']);
  expect(work).toHaveAttribute('aria-pressed', 'true');
});

test('quick note creation supports a body alone, IME input, and recovery after a failed save', async () => {
  vi.mocked(api.listQuickNotes).mockResolvedValue([]);
  vi.mocked(api.saveQuickNote).mockRejectedValueOnce(new Error('offline')).mockResolvedValue(note);
  mount({ initialView: 'notes' });
  fireEvent.click(screen.getByRole('button', { name: 'New memo' }));
  const body = screen.getByLabelText('Memo text');
  expect(body).not.toHaveAttribute('maxlength');
  expect(screen.getByLabelText('Title')).not.toHaveAttribute('maxlength');
  expect(body).toHaveFocus();
  const save = screen.getByRole('button', { name: 'Save' });
  expect(save).toBeDisabled();
  fireEvent.change(body, { target: { value: note.content } });
  fireEvent.keyDown(body, { key: 'Enter', ctrlKey: true, isComposing: true });
  expect(api.saveQuickNote).not.toHaveBeenCalled();
  fireEvent.keyDown(body, { key: 'Enter', ctrlKey: true });
  await screen.findByText(/Could not save/);
  expect(body).toHaveValue(note.content);
  fireEvent.click(save);
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  expect(api.saveQuickNote).toHaveBeenLastCalledWith({ title: '', content: note.content, group_id: null }, undefined);
  expect(api.createTask).not.toHaveBeenCalled();
});

test('memo reader renders Markdown links and lists while editing keeps the exact source', async () => {
  const url = 'https://example.com/products/campus?type=1&mode=full';
  const content = [
    '## 调研记录', '',
    '1. ' + url + ' 学校解决方案',
    '2. [查看报告](https://example.org/report) **重点**', '',
    '| 项目 | 进度 |', '| --- | --- |', '| 教学 | 完成 |', '',
    '`https://example.com/code`', '', '<script>ignored()</script>',
  ].join('\n');
  vi.mocked(api.listQuickNotes).mockResolvedValue([note]);
  vi.mocked(api.readQuickNote).mockResolvedValue({ ...note, content });
  mount({ initialView: 'notes' });
  fireEvent.click(await screen.findByRole('button', { name: 'Open memo: Field notes' }));
  const article = await screen.findByRole('article');
  const reader = within(article);
  expect(await reader.findByRole('heading', { name: '调研记录' })).toBeVisible();
  expect(reader.getAllByRole('listitem')).toHaveLength(2);
  const link = reader.getByRole('link', { name: url });
  expect(link).toHaveAttribute('href', url);
  expect(link).toHaveAttribute('target', '_blank');
  expect(link).toHaveAttribute('rel', 'noopener noreferrer');
  expect(reader.getByRole('link', { name: '查看报告' })).toHaveAttribute('href', 'https://example.org/report');
  expect(reader.getAllByRole('link')).toHaveLength(2);
  expect(reader.getByRole('table')).toHaveTextContent('教学');
  expect(reader.getByText('重点').tagName).toBe('STRONG');
  expect(article.querySelector('script')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Edit' }));
  expect(screen.getByLabelText('Memo text')).toHaveValue(content);
  expect(screen.getByRole('button', { name: 'Save' })).toBeDisabled();
});

test('note details fetch the full text, edit with a version and confirm deletion', async () => {
  vi.mocked(api.listQuickNotes).mockResolvedValue([{ ...note, content: 'Preview' }]);
  vi.mocked(api.readQuickNote).mockResolvedValue(note);
  vi.mocked(api.saveQuickNote).mockResolvedValue(note);
  vi.mocked(api.deleteQuickNote).mockResolvedValue(undefined);
  mount({ initialView: 'notes' });
  fireEvent.click(await screen.findByRole('button', { name: 'Open memo: Field notes' }));
  const reader = await screen.findByRole('article');
  const header = screen.getByRole('dialog').querySelector('header')!;
  expect(within(header).getByText(note.title)).toBeVisible();
  expect(within(header).getByText('Ungrouped')).toBeVisible();
  expect(within(header).getByText(/^Updated /)).toBeVisible();
  expect(reader.textContent).toBe(note.content);
  fireEvent.click(screen.getByRole('button', { name: 'Edit' }));
  const editor = screen.getByRole('dialog');
  expect(editor.querySelector('footer')).toBeNull();
  expect(within(editor).queryByRole('button', { name: 'Cancel' })).toBeNull();
  expect(within(header).getByRole('button', { name: 'Close' })).toBeVisible();
  expect(within(header).getByRole('button', { name: 'Save' })).toBeDisabled();
  expect(within(editor).getByLabelText('Title')).toHaveValue(note.title);
  expect(within(editor).getByLabelText('Group')).toHaveValue('');
  expect(screen.getByLabelText('Memo text')).toHaveValue(note.content);
  fireEvent.change(screen.getByLabelText('Memo text'), { target: { value: 'Revised' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(api.saveQuickNote).toHaveBeenCalledWith({ title: note.title, content: 'Revised', group_id: null }, note));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  fireEvent.click(await screen.findByRole('button', { name: 'Open memo: Field notes' }));
  fireEvent.click(await screen.findByRole('button', { name: 'Delete' }));
  expect(api.deleteQuickNote).not.toHaveBeenCalled();
  const prompt = await screen.findByRole('alertdialog');
  fireEvent.click(within(prompt).getByRole('button', { name: 'Delete' }));
  await waitFor(() => expect(api.deleteQuickNote).toHaveBeenCalledWith(note));
  expect(api.deleteTask).not.toHaveBeenCalled();
  expect(api.listTaskRuns).not.toHaveBeenCalled();
});

test('creating a label selects it and prefills a new memo, deleting the group keeps the memos', async () => {
  const group = { id: 'g', name: 'Work', count: 0 };
  vi.mocked(api.saveMemoGroup).mockResolvedValue(group);
  vi.mocked(api.saveQuickNote).mockResolvedValue({ ...note, group_id: 'g' });
  mount({ initialView: 'notes' });
  fireEvent.click(screen.getByRole('button', { name: 'New group' }));
  fireEvent.change(screen.getByLabelText('Group name'), { target: { value: group.name } });
  vi.mocked(api.listMemoGroups).mockResolvedValue({ groups: [group], ungrouped: 0 });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await screen.findByRole('button', { name: 'Work', pressed: true });
  expect(api.saveMemoGroup).toHaveBeenCalledWith('Work', undefined);
  fireEvent.click(screen.getByRole('button', { name: 'New memo' }));
  expect(screen.getByRole('combobox', { name: 'Group' })).toHaveValue('g');
  fireEvent.change(screen.getByLabelText('Memo text'), { target: { value: 'Plan' } });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(api.saveQuickNote).toHaveBeenCalledWith({ title: '', content: 'Plan', group_id: 'g' }, undefined));
  await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  fireEvent.click(screen.getByRole('button', { name: 'Manage group' }));
  fireEvent.click(screen.getByRole('button', { name: 'Delete group' }));
  const prompt = await screen.findByRole('alertdialog');
  expect(prompt).toHaveTextContent('Ungrouped');
  fireEvent.click(within(prompt).getByRole('button', { name: 'Delete' }));
  await screen.findByRole('button', { name: 'Ungrouped', pressed: true });
  expect(api.deleteMemoGroup).toHaveBeenCalledWith('g');
  expect(api.deleteQuickNote).not.toHaveBeenCalled();
});

test('manual tasks show run status in the list and execution controls in details', async () => {
  mount();
  fireEvent.click(screen.getByRole('button', { name: /^Manual runs/ }));
  const row = await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  expect(within(row).getByText('No runs yet')).toBeVisible();
  expect(screen.queryByRole('button', { name: 'Refresh tasks' })).toBeNull();
  expect(screen.getByRole('listitem').querySelector('.task-kind-icon')).toBeNull();
  expect(within(screen.getByRole('listitem')).getAllByRole('button')).toEqual([row]);
  fireEvent.click(row);
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
  const editor = await screen.findByRole('form', { name: 'Task details' });
  expect(within(editor).getByText('Created manually')).toBeVisible();
  expect(within(editor).queryByRole('button', { name: 'Open original chat' })).not.toBeInTheDocument();
  expect(editor.querySelector('input[type="datetime-local"]')).toBeNull();
});

test('chat tasks open the creating conversation even when a different agent executes them', async () => {
  const linked = { ...task, source: 'agent' as const, source_conversation_id: 'original' };
  vi.mocked(api.listTasks).mockResolvedValue([linked]);
  vi.mocked(api.readTask).mockResolvedValue(linked);
  vi.mocked(api.listConversations).mockImplementation(async (scope) => scope === 'agent-b'
    ? [{ id: 'original', agent_id: scope, title: 'Original chat', message_count: 1, is_pinned: false, created_at: task.created_at, updated_at: task.updated_at }]
    : []);
  const onOpenConversation = vi.fn();
  mount({ agents: taskAgents, onOpenConversation });

  await openTask();
  expect(screen.queryByText('Created manually')).not.toBeInTheDocument();
  fireEvent.click(await screen.findByRole('button', { name: 'Open original chat' }));
  await waitFor(() => expect(onOpenConversation).toHaveBeenCalledWith('agent-b', 'original'));
});

test('rows show the result channel after the executor', async () => {
  const scheduled: AssistantTask = {
    ...task, schedule: {
      rule: { kind: 'interval', seconds: 600 },
      conversation_id: null, notify_channel_id: familyChannel.id,
    },
  };
  vi.mocked(api.listTasks).mockResolvedValue([scheduled, { ...task, title: 'No channel', seq: 2 }]);
  mount({ agents: taskAgents });
  const row = await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  const channel = await within(row).findByTitle('Send run results to · Family group');
  expect(within(channel).getByText('Family group')).toBeVisible();
  expect(row).toHaveAccessibleDescription('Send run results to · Family group');
  expect(channel.previousElementSibling).toHaveTextContent('Lesson planner');
  expect(within(row).queryByText('Work group')).not.toBeInTheDocument();
  const plain = screen.getByRole('button', { name: 'Open task: No channel' });
  expect(plain.querySelector('.task-row-channel')).toBeNull();
  expect(api.listChannels).toHaveBeenCalledTimes(1);
});

test('selecting a task view requests the matching server filter', async () => {
  mount();
  await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  const nav = within(screen.getByRole('navigation', { name: 'Task filters' }));
  expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'manual' }));
  for (const [label, view] of [
    ['With runs', 'manual_with_runs'], ['Never run', 'manual_without_runs'],
    ['Automatic runs', 'scheduled'], ['Active', 'automatic'], ['Paused', 'paused'], ['Ended', 'ended'],
  ]) {
    fireEvent.click(nav.getByRole('button', { name: new RegExp(`^${label}`) }));
    await waitFor(() => expect(api.listTasks).toHaveBeenLastCalledWith(expect.objectContaining({ view })));
    expect(nav.getAllByRole('button', { expanded: true })).toHaveLength(1);
  }
  const schedules = nav.getByRole('button', { name: /^Automatic runs/ });
  fireEvent.click(schedules);
  expect(nav.queryByRole('button', { name: 'Ended' })).toBeNull();
  fireEvent.click(schedules);
  expect(nav.getByRole('button', { name: 'Ended', pressed: true })).toBeVisible();
});

test('summary failures hide stale counts and retry without blocking the task list', async () => {
  vi.mocked(api.taskSummary).mockRejectedValueOnce(new Error('summary offline'));
  mount();
  expect(await screen.findByRole('button', { name: 'Open task: Prepare the lesson' })).toBeVisible();
  const alert = await screen.findByRole('alert');
  expect(alert).toHaveTextContent('summary offline');
  expect(screen.getByRole('navigation').querySelector('.task-category-count') === null).toBe(true);
  vi.mocked(api.taskSummary).mockResolvedValue({ manual: 1, scheduled: 0, automatic: 0, total: 1, today: 1, added_today: 1 });
  fireEvent.click(within(alert).getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(screen.getByRole('button', { name: 'All manual tasks' })).toHaveAccessibleDescription('1'));
});

test('search and keyboard-navigable vertical filters share the sidebar, leaving capture in the main pane', async () => {
  const { container } = mount();
  await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  const filters = within(container.querySelector<HTMLElement>('.context-pane')!);
  const main = within(container.querySelector<HTMLElement>('.main-pane')!);
  expect(filters.getByRole('search')).toBeVisible();
  expect(filters.getByRole('navigation')).toBeVisible();
  expect(filters.queryByRole('checkbox')).toBeNull();
  expect(main.queryByRole('tablist')).toBeNull();
  expect(main.getByRole('button', { name: 'New manual task' })).toBeVisible();
  fireEvent.click(filters.getByRole('button', { name: /^Manual runs/ }));
  fireEvent.keyDown(filters.getByRole('button', { name: /^Manual runs/ }), { key: 'ArrowDown' });
  expect(filters.getByRole('button', { name: /^Automatic runs/ })).toHaveFocus();
  fireEvent.keyDown(filters.getByRole('button', { name: /^Automatic runs/ }), { key: 'ArrowUp' });
  expect(filters.getByRole('button', { name: /^Manual runs/ })).toHaveFocus();
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
});

test('searching from a task detail returns to results without stealing focus', async () => {
  mount();
  await openTask();
  const search = screen.getByRole('textbox', { name: 'Search titles or notes' });
  search.focus();
  fireEvent.change(search, { target: { value: 'lesson' } });
  expect(search).toHaveFocus();
  expect(screen.queryByRole('form', { name: 'Task details' })).toBeNull();
  await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ search: 'lesson' })));
  await openTask();
  fireEvent.click(screen.getByRole('button', { name: 'With runs' }));
  await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'manual_with_runs', search: 'lesson' })));
});

test('old searches cannot replace a newer result', async () => {
  const old = deferred<AssistantTask[]>();
  vi.mocked(api.listTasks).mockImplementation(async (query) => {
    if (query?.search === 'old') return old.promise;
    if (query?.search === 'new') return [{ ...task, title: 'New result' }];
    return [task];
  });
  mount();
  await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  const search = screen.getByRole('textbox', { name: 'Search titles or notes' });
  fireEvent.change(search, { target: { value: 'old' } });
  await waitFor(() => expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ search: 'old' })));
  fireEvent.change(search, { target: { value: 'new' } });
  await screen.findByRole('button', { name: 'Open task: New result' });
  await act(async () => old.resolve([{ ...task, title: 'Old result' }]));
  expect(screen.getByRole('button', { name: 'Open task: New result' })).toBeVisible();
  expect(screen.queryByRole('button', { name: 'Open task: Old result' })).not.toBeInTheDocument();
});

test('empty search explains the result and offers clearing without changing the selected view', async () => {
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.search ? [] : [task]);
  mount();
  await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  fireEvent.change(screen.getByRole('textbox', { name: 'Search titles or notes' }), { target: { value: 'missing' } });
  expect(await screen.findByRole('heading', { name: 'No matching tasks' })).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Clear search' }));
  expect(await screen.findByRole('button', { name: 'Open task: Prepare the lesson' })).toBeVisible();
  expect(screen.getByRole('button', { name: 'All manual tasks' })).toHaveAttribute('aria-pressed', 'true');
});

test('load more fetches the next page and preserves earlier tasks', async () => {
  const firstPage = Array.from({ length: 100 }, (_, index) => ({ ...task, seq: index + 2, title: `Task ${index}` }));
  vi.mocked(api.listTasks).mockImplementation(async (query) => query?.offset ? [{ ...task, title: 'The next page' }] : firstPage);
  mount();
  fireEvent.click(await screen.findByRole('button', { name: 'Load more' }));
  expect(await screen.findByRole('button', { name: 'Open task: The next page' })).toBeVisible();
  expect(screen.getByRole('button', { name: 'Open task: Task 0' })).toBeVisible();
  expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ offset: 100 }));
});

test('back flushes pending edits before returning to the list', async () => {
  mount();
  await openTask();
  fireEvent.change(screen.getByRole('textbox', { name: /Title/ }), { target: { value: 'Keep this draft' } });
  fireEvent.click(screen.getByRole('button', { name: 'Back to tasks' }));
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledWith('1', expect.objectContaining({ title: 'Keep this draft' })));
  await screen.findByRole('button', { name: /Open task/ });
});

test('detail header uses an icon back button and auto-saves edits with status in the header', async () => {
  mount({ agents: taskAgents });
  await openTask();
  const form = await screen.findByRole('form', { name: 'Task details' });
  await waitFor(() => expect(within(form).getByRole('button', { name: 'Run now' })).toBeEnabled());
  const back = screen.getByRole('button', { name: 'Back to tasks' });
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

test('one form contains task content, schedule and execution above history and saves settings before running', async () => {
  useScheduled();
  mount({ agents: taskAgents });
  await openTask();
  const form = await screen.findByRole('form', { name: 'Task details' });
  const runPanel = screen.getByRole('region', { name: 'Ask AI to execute' });
  const runsCard = screen.getByRole('heading', { name: 'Runs' }).closest('section');
  expect(runsCard).not.toBeNull();
  expect(form).toContainElement(runPanel);
  expect(runsCard?.parentElement).toBe(form.parentElement);
  expect(runsCard).toHaveClass('task-runs-card');
  const schedule = within(form).getByRole('radiogroup', { name: 'Schedule' });
  expect(within(form).getByLabelText('Notes').compareDocumentPosition(schedule) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(runPanel.compareDocumentPosition(schedule) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(schedule.compareDocumentPosition(runsCard as Node) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(screen.getAllByRole('combobox', { name: 'Executor' })).toHaveLength(1);
  expect(screen.getAllByRole('textbox', { name: 'Execution instructions' })).toHaveLength(1);
  const agentSelect = within(runPanel).getByRole('combobox', { name: 'Executor' });
  const instructions = within(runPanel).getByRole('textbox', { name: 'Execution instructions' });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
  fireEvent.change(agentSelect, { target: { value: 'agent-b' } });
  fireEvent.change(instructions, { target: { value: 'Keep the summary short.' } });
  expect(screen.getByText('Waiting to save')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Run now' }));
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
  const runPanel = await screen.findByRole('region', { name: 'Ask AI to execute' });
  const select = within(runPanel).getByRole('combobox', { name: 'Executor' });
  await waitFor(() => expect(within(select).getByRole('option', { name: 'Study group' })).toBeInTheDocument());
  const optgroups = within(select).getAllByRole('group');
  expect(optgroups.map((group) => group.getAttribute('label'))).toEqual(['Agents', 'Agent groups']);
  expect(within(optgroups[0]).getByRole('option', { name: 'Lesson planner' })).toBeInTheDocument();
  expect(within(optgroups[1]).getByRole('option', { name: 'Study group' })).toBeInTheDocument();

  fireEvent.change(select, { target: { value: 'group:group-a' } });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
  fireEvent.click(screen.getByRole('button', { name: 'Run now' }));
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
  vi.mocked(api.listTasks).mockResolvedValue([groupTask]);
  vi.mocked(api.readTask).mockResolvedValue(groupTask);
  vi.mocked(api.listTaskRuns).mockResolvedValue([groupRun]);
  const onOpenConversation = vi.fn();
  mount({ agents: taskAgents, onOpenConversation });
  const rowButton = await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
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
  const unassigned: AssistantTask = { ...task, kind: 'manual', executor_agent_id: null };
  vi.mocked(api.listTasks).mockResolvedValue([unassigned]);
  vi.mocked(api.readTask).mockResolvedValue(unassigned);
  mount({ agents: taskAgents });
  await openTask();
  const runPanel = await screen.findByRole('region', { name: 'Ask AI to execute' });
  const executor = within(runPanel).getByRole('combobox', { name: 'Executor' });
  expect(executor).toBeRequired();
  expect(executor).toHaveAttribute('aria-invalid', 'true');
  expect(executor).toHaveDisplayValue('Choose an agent or agent group');
  const execute = screen.getByRole('button', { name: 'Run now' });
  await waitFor(() => expect(execute).toBeDisabled());
  fireEvent.change(within(runPanel).getByRole('combobox', { name: 'Executor' }), { target: { value: 'agent-a' } });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
});

test('detail header keeps completion status and creation time without internal metadata', async () => {
  mount({ agents: taskAgents });
  await openTask();
  const header = screen.getByRole('button', { name: 'Back to tasks' }).closest('header')!;
  const meta = header.querySelector<HTMLElement>('.task-detail-meta')!;
  expect(within(meta).getByText('Manual tasks')).toHaveClass('task-status');
  expect(within(meta).getByText(`Created ${formatTaskTime(task.created_at, 'en')}`)).toBeVisible();
  expect(meta).not.toHaveTextContent('abc123');
  expect(meta).not.toHaveTextContent('Source');
});

test('detail view has no structural accessibility violations', async () => {
  const { container } = mount({ agents: taskAgents });
  await openTask();
  await screen.findByRole('form', { name: 'Task details' });
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
});

test('dirty edits are saved before running, while double clicks still produce only one execution', async () => {
  const order: string[] = [];
  vi.mocked(api.updateTask).mockImplementation(async (_id, payload) => { order.push('save'); return { ...task, ...payload }; });
  vi.mocked(api.runTask).mockImplementation(async () => { order.push('run'); return run; });
  mount();
  await openTask();
  const input = screen.getByRole('textbox', { name: /Title/ });
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
  fireEvent.change(input, { target: { value: 'Updated task' } });
  const execute = screen.getByRole('button', { name: 'Run now' });
  fireEvent.click(execute); fireEvent.click(execute);
  await waitFor(() => expect(order).toEqual(['save', 'run']));
  expect(api.updateTask).toHaveBeenCalledWith(String(task.seq), expect.objectContaining({ title: 'Updated task' }));
});

test('failed saves never start execution and keep the draft', async () => {
  vi.mocked(api.updateTask).mockRejectedValueOnce(new Error('save offline'));
  mount();
  await openTask();
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
  const title = screen.getByRole('textbox', { name: /Title/ });
  fireEvent.change(title, { target: { value: 'My unsaved task' } });
  fireEvent.click(screen.getByRole('button', { name: 'Run now' }));
  expect(await screen.findByText('save offline')).toBeVisible();
  expect(screen.getByText('Auto save failed; retrying')).toBeVisible();
  expect(api.runTask).not.toHaveBeenCalled();
  expect(title).toHaveValue('My unsaved task');
  const header = screen.getByRole('button', { name: 'Back to tasks' }).closest('header')!;
  fireEvent.click(within(header).getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledTimes(2));
  await waitFor(() => expect(within(header).getByText('Auto saved')).toBeVisible());
  expect(api.runTask).not.toHaveBeenCalled();
});

test('the history arrow appends ten older runs and preserves expanded rows across polls', async () => {
  const rows = Array.from({ length: 23 }, (_, i) => ({
    ...run, id: String(i), status: 'completed' as const, started_at: new Date(Date.parse(run.started_at) - i * 60000).toISOString(),
  }));
  vi.mocked(api.listTaskRuns).mockImplementation(async (_, limit, before) => {
    const start = before ? rows.findIndex(item => item.id === before) + 1 : 0;
    return rows.slice(start, start + limit);
  });
  mount();
  await openTask();
  const arrow = await screen.findByRole('button', { name: 'Load older runs' });
  const times = () => Array.from(document.querySelectorAll('.task-run-entry time'), node => node.getAttribute('datetime'));
  expect(times()).toEqual(rows.slice(0, 10).map(item => item.started_at));
  fireEvent.click(arrow);
  await waitFor(() => expect(times()).toEqual(rows.slice(0, 20).map(item => item.started_at)));
  rows.unshift({ ...rows[0], id: 'new', started_at: '2026-12-16T00:00:00Z' });
  fireEvent(document, new Event('visibilitychange'));
  await waitFor(() => expect(times()).toEqual(rows.slice(0, 21).map(item => item.started_at)));
  fireEvent.click(arrow);
  await waitFor(() => expect(times()).toEqual(rows.map(item => item.started_at)));
  expect(arrow).not.toBeInTheDocument();
});

test('full history responses from older servers do not duplicate earlier pages', async () => {
  vi.mocked(api.listTaskRuns).mockResolvedValue(Array.from({ length: 13 }, (_, i) => ({
    ...run, id: String(i), status: 'completed' as const,
  })));
  mount();
  await openTask();
  const arrow = await screen.findByRole('button', { name: 'Load older runs' });
  fireEvent.click(arrow);
  await waitFor(() => expect(arrow).not.toBeInTheDocument());
  expect(document.querySelectorAll('.task-run-entry')).toHaveLength(13);
});

test('a failed page can be retried without losing rows or disabling manual execution', async () => {
  const runs = Array.from({ length: 20 }, (_, i) => ({ ...run, id: String(i), status: 'completed' as const }));
  vi.mocked(api.listTaskRuns).mockResolvedValueOnce(runs.slice(0, 11))
    .mockRejectedValueOnce(new Error('offline')).mockResolvedValueOnce(runs.slice(10));
  mount({ agents: taskAgents });
  await openTask();
  const history = within(await screen.findByRole('region', { name: 'Runs' }));
  fireEvent.click(await history.findByRole('button', { name: 'Load older runs' }));
  const retry = await history.findByRole('button', { name: 'Retry' });
  expect(history.getAllByRole('listitem')).toHaveLength(10);
  expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled();
  fireEvent.click(retry);
  await waitFor(() => expect(history.getAllByRole('listitem')).toHaveLength(20));
  expect(history.queryByRole('button', { name: 'Load older runs' })).toBeNull();
});

test('run-history errors expose retry and do not claim an empty history', async () => {
  vi.mocked(api.listTaskRuns).mockRejectedValue(new Error('history offline'));
  mount();
  await openTask();
  expect(await screen.findByText('history offline')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Change type' })).toBeDisabled();
  expect(screen.queryByText('No runs yet.')).not.toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Run now' })).toBeDisabled();
  vi.mocked(api.listTaskRuns).mockResolvedValue([]);
  fireEvent.click(screen.getByRole('button', { name: 'Retry' }));
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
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


test('a running execution allows cancellation but blocks conversion and deletion', async () => {
  vi.mocked(api.listTaskRuns).mockResolvedValueOnce([]).mockResolvedValue([run]);
  vi.mocked(api.cancelTaskRun).mockResolvedValue({ ...run, status: 'cancelled' });
  mount();
  await openTask();
  const execute = screen.getByRole('button', { name: 'Run now' });
  await waitFor(() => expect(execute).toBeEnabled());
  fireEvent.click(execute);
  const cancel = await screen.findByRole('button', { name: 'Cancel run' });
  expect(api.updateTask).not.toHaveBeenCalled();
  expect(screen.getByRole('button', { name: 'Change type' })).toBeDisabled();
  expect(screen.getByRole('button', { name: 'Delete' })).toBeDisabled();
  expect(screen.queryByRole('button', { name: 'Mark done' })).toBeNull();
  vi.mocked(api.listTaskRuns).mockResolvedValue([{ ...run, status: 'cancelled' }]);
  fireEvent.click(cancel);
  await waitFor(() => expect(api.cancelTaskRun).toHaveBeenCalledWith(String(task.seq), run.id));
  expect(await screen.findByText('Cancelled')).toBeVisible();
  expect(api.updateTask).not.toHaveBeenCalled();
});

test('a blank title cannot be saved automatically', async () => {
  mount();
  await openTask();
  await waitFor(() => expect(screen.getByRole('button', { name: 'Run now' })).toBeEnabled());
  const title = screen.getByRole('textbox', { name: 'Title' });
  fireEvent.change(title, { target: { value: '  ' } });
  const message = 'Enter a title of up to 200 characters.';
  expect(title).toHaveAccessibleDescription(message);
  expect(title).toHaveAttribute('aria-invalid', 'true');
  expect(title.closest('.form-field')?.querySelector('.form-field-heading small.task-field-warning')).toHaveTextContent(message);
  expect(screen.getByText('Complete the required fields to save')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Run now' })).toBeDisabled();
  expect(screen.queryByRole('button', { name: 'Save' })).not.toBeInTheDocument();
  await act(async () => { await sleep(AUTO_SAVE_DELAY_MS + 150); });
  expect(api.updateTask).not.toHaveBeenCalled();
  fireEvent.change(title, { target: { value: task.title } });
  expect(screen.queryByText(message)).not.toBeInTheDocument();
  expect(title).not.toHaveAttribute('aria-invalid');
});


test('one-time tasks keep the last run time and flag failures without a success badge', async () => {
  const once: AssistantTask = {
    ...task, status: 'done',
    schedule: { rule: { kind: 'once', at: task.created_at }, enabled: false, conversation_id: null, notify_channel_id: null },
  };
  vi.mocked(api.listTasks).mockResolvedValue([
    { ...once, last_run: { ...run, status: 'completed' } },
    { ...once, seq: 2, title: 'Another reminder', last_run: { ...run, status: 'failed' } },
  ]);
  mount();
  const row = await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  expect(row).toHaveTextContent('Ended');
  expect(row).toHaveTextContent(`Last run ${formatTaskTime(run.started_at, 'en')}`);
  expect(row).not.toHaveTextContent('Succeeded');
  expect(screen.getByRole('button', { name: 'Open task: Another reminder' })).toHaveTextContent('Failed');
});

test('active recurring schedules show both the last and next run times', async () => {
  const nextAt = '2026-12-15T01:05:00Z';
  vi.mocked(api.listTasks).mockResolvedValue([{
    ...task, last_run: { ...run, status: 'completed' },
    schedule: {
      rule: { kind: 'interval', seconds: 300 }, enabled: true, next_at: nextAt,
      conversation_id: null, notify_channel_id: null,
    },
  }]);
  mount();
  const row = await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  expect(row).toHaveTextContent(`Last run ${formatTaskTime(run.started_at, 'en')}`);
  expect(row).toHaveTextContent(`Next run ${formatTaskTime(nextAt, 'en', true)}`);
  expect(row).not.toHaveTextContent('Succeeded');
});

test('paused schedules show the last run time only when a run exists', async () => {
  const paused: AssistantTask = {
    ...task,
    schedule: { rule: { kind: 'interval', seconds: 300 }, enabled: false, conversation_id: null, notify_channel_id: null },
  };
  const started_at = '2026-12-16T03:35:00Z';
  vi.mocked(api.listTasks).mockResolvedValue([
    { ...paused, last_run: { started_at, status: 'completed' } },
    { ...paused, seq: 2, title: 'Never started' },
  ]);
  mount();
  const row = await screen.findByRole('button', { name: 'Open task: Prepare the lesson' });
  expect(row).toHaveTextContent('Paused');
  expect(row).toHaveTextContent(`Last run ${formatTaskTime(started_at, 'en')}`);
  expect(row).not.toHaveTextContent('Succeeded');
  expect(screen.getByRole('button', { name: 'Open task: Never started' })).not.toHaveTextContent('Last run');
});

test('a completed manual run can be repeated from details without duplicate submissions', async () => {
  const started = deferred<AssistantTaskRun>();
  vi.mocked(api.runTask).mockReturnValue(started.promise);
  vi.mocked(api.listTasks).mockResolvedValue([{ ...task, last_run: { ...run, status: 'completed' } }]);
  mount();
  expect(await screen.findByText('Succeeded')).toBeVisible();
  await openTask();
  const execute = screen.getByRole('button', { name: 'Run now' });
  await waitFor(() => expect(execute).toBeEnabled());
  fireEvent.click(execute);
  fireEvent.click(execute);
  await waitFor(() => expect(api.runTask).toHaveBeenCalledTimes(1));
  expect(api.updateTask).not.toHaveBeenCalled();
  await act(async () => started.resolve(run));
});

test('required markers follow the active timing rule and leave optional fields unmarked', async () => {
  useScheduled();
  mount({ agents: taskAgents });
  await openTask();
  const form = screen.getByRole('form', { name: 'Task details' });
  const marked = () => Array.from(form.querySelectorAll('.required-marker'), (marker) => marker.parentElement?.textContent);
  expect(screen.getAllByRole('radio')).toHaveLength(3);
  fireEvent.click(screen.getByRole('radio', { name: 'Fixed interval' }));
  expect(marked()).toEqual(['Title*', 'Executor*', 'Schedule *', 'Next run time*', 'Check interval*']);
  expect(screen.getByRole('spinbutton', { name: 'Check interval' })).toBeRequired();
  fireEvent.click(screen.getByRole('radio', { name: 'Calendar repeat' }));
  const frequency = screen.getByRole('combobox', { name: 'Frequency' });
  expect(marked()).toEqual(['Title*', 'Executor*', 'Schedule *', 'Frequency*', 'Time*', 'Timezone offset*']);
  fireEvent.change(frequency, { target: { value: 'weekly' } });
  expect(marked()).toContain('Day of week*');
  fireEvent.change(frequency, { target: { value: 'monthly' } });
  expect(marked()).toContain('Days of the month*');
  fireEvent.change(frequency, { target: { value: 'custom' } });
  expect(marked()).toEqual(['Title*', 'Executor*', 'Schedule *', 'Frequency*', 'Run time*', 'Timezone offset*']);
});

test('calendar plans show the next run as the frequency hint without a summary banner', async () => {
  const next = '2030-01-22T01:00:00Z';
  const scheduled: AssistantTask = { ...task, schedule: {
    rule: { kind: 'cron', expression: '0 9 * * *', timezone: '+08:00' },
    next_at: next, conversation_id: null, notify_channel_id: null,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([scheduled]);
  vi.mocked(api.readTask).mockResolvedValue(scheduled);
  mount({ agents: taskAgents });
  await openTask();
  const form = screen.getByRole('form', { name: 'Task details' });
  expect(within(form).getByRole('combobox', { name: 'Frequency' })).toHaveAccessibleDescription('Next run ' + formatTaskTime(next, 'en'));
  expect(form.querySelector('.cron-summary')).toBeNull();
  expect(within(form).getAllByText(/^Next run /)).toHaveLength(1);
});

test('recurring plans show the next run under Schedule without execution switches', async () => {
  const scheduled: AssistantTask = { ...task, schedule: {
    rule: { kind: 'interval', seconds: 3600 },
    next_at: '2030-01-22T02:30:00Z', conversation_id: null, notify_channel_id: null,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([scheduled]);
  vi.mocked(api.readTask).mockResolvedValue(scheduled);
  mount({ agents: taskAgents });
  await openTask();
  const manual = await screen.findByRole('button', { name: 'Run now' });
  await waitFor(() => expect(manual).toBeEnabled());
  const execution = screen.getByRole('region', { name: 'Ask AI to execute' });
  expect(screen.getByRole('checkbox', { name: 'Pause schedule' })).toBeChecked();
  expect(within(execution).queryByRole('checkbox')).not.toBeInTheDocument();
  const next = screen.getByLabelText('Next run time*') as HTMLInputElement;
  expect(next).toHaveAttribute('step', '1');
  expect(new Date(next.value).toISOString()).toBe('2030-01-22T02:30:00.000Z');
  expect(api.runTask).not.toHaveBeenCalled();
});

test('an interval starts at the selected second and keeps that time across unit changes', async () => {
  mount({ agents: taskAgents });
  fireEvent.click(screen.getByRole('button', { name: /^Automatic runs/ }));
  fireEvent.click(screen.getByRole('button', { name: 'New scheduled task' }));
  fireEvent.change(screen.getByRole('textbox', { name: 'Title' }), { target: { value: 'Collect updates' } });
  fireEvent.change(screen.getByRole('combobox', { name: 'Executor' }), { target: { value: 'agent-a' } });
  fireEvent.click(screen.getByRole('radio', { name: 'Fixed interval' }));
  const next = screen.getByLabelText('Next run time*');
  const create = screen.getByRole('button', { name: 'Create and enable' });
  fireEvent.change(next, { target: { value: '2001-01-01T12:00:15' } });
  expect(create).toBeDisabled();
  expect(next).toHaveAttribute('aria-invalid', 'true');
  const at = '2099-03-01T12:00:15.000Z';
  fireEvent.change(next, { target: { value: toLocalInput(at, true) } });
  fireEvent.change(screen.getByRole('combobox', { name: 'Interval unit' }), { target: { value: '1' } });
  fireEvent.change(screen.getByRole('spinbutton', { name: 'Check interval' }), { target: { value: '90' } });
  fireEvent.click(create);
  expect(api.createTask).toHaveBeenCalledWith(expect.objectContaining({
    schedule: expect.objectContaining({ next_at: at, rule: { kind: 'interval', seconds: 90 } }),
  }));
});

test('changing only the next interval run saves once, without replaying it on a title edit', async () => {
  const scheduled: AssistantTask = { ...task, schedule: {
    rule: { kind: 'interval', seconds: 600 }, next_at: '2099-01-22T02:30:17Z',
    conversation_id: null, notify_channel_id: null,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([scheduled]);
  vi.mocked(api.readTask).mockResolvedValue(scheduled);
  mount({ agents: taskAgents });
  await openTask();
  const at = '2099-01-22T02:30:40.000Z';
  fireEvent.change(screen.getByLabelText('Next run time*'), { target: { value: toLocalInput(at, true) } });
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledTimes(1));
  expect(vi.mocked(api.updateTask).mock.calls[0][1].schedule?.next_at).toBe(at);
  await act(async () => { await sleep(AUTO_SAVE_DELAY_MS + 100); });
  expect(api.updateTask).toHaveBeenCalledTimes(1);
  fireEvent.change(screen.getByRole('textbox', { name: 'Title' }), { target: { value: 'New title' } });
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledTimes(2));
  expect(vi.mocked(api.updateTask).mock.calls[1][1].schedule).not.toHaveProperty('next_at');
});

test.each([
  ['zh', '仅一次', '下次执行'],
  ['en', 'Once', 'Next run'],
])('scheduled rows distinguish once and recurring schedules in %s', async (locale, single, recurring) => {
  localStorage.setItem('weiagent-locale', locale);
  const at = '2030-01-22T02:30:00Z';
  const schedule = { conversation_id: null, notify_channel_id: null };
  vi.mocked(api.listTasks).mockResolvedValue([
    task,
    { ...task, seq: 2, title: 'Once', schedule: { ...schedule, rule: { kind: 'once', at } } },
    { ...task, seq: 3, title: 'Daily', schedule: { ...schedule, rule: { kind: 'cron', expression: '30 10 * * *', timezone: '+08:00' }, next_at: at } },
    { ...task, seq: 4, title: 'Interval', schedule: { ...schedule, rule: { kind: 'interval', seconds: 600 }, next_at: at } },
  ]);
  mount();
  const time = formatTaskTime(at, locale);
  expect(await screen.findByText(single + ' · ' + time)).toBeVisible();
  expect(screen.getByText(recurring + ' ' + time)).toBeVisible();
  expect(screen.getByText(recurring + ' ' + formatTaskTime(at, locale, true))).toBeVisible();
  expect(screen.getByText(task.title).closest('.task-row-open')?.querySelector('.task-plan-meta')).toBeNull();
});

test('ended schedules retain their original rule without a future run or checkoff', async () => {
  const at = '2026-12-24T03:50:00Z';
  vi.mocked(api.listTasks).mockResolvedValue([{ ...task, status: 'done', schedule: {
    enabled: false, conversation_id: null, notify_channel_id: null, rule: { kind: 'once', at }, next_at: null,
  } }]);
  mount();
  expect(await screen.findByText('Once · ' + formatTaskTime(at, 'en'))).toBeVisible();
  expect(within(screen.getByRole('listitem')).getByText('Ended')).toBeVisible();
  expect(screen.queryByRole('checkbox')).toBeNull();
  expect(screen.queryByText(/^Next run/)).toBeNull();
});

test.each([
  ['zh', '仅一次', '执行时间', '执行时间必须晚于当前时间。'],
  ['en', 'Once', 'Time', 'Choose an execution time in the future.'],
])('a past time blocks queued saves and shows a localized toast in %s', async (locale, once, time, message) => {
  localStorage.setItem('weiagent-locale', locale);
  useScheduled();
  mount({ agents: taskAgents });
  fireEvent.click(await screen.findByText(task.title, { selector: '.task-row-title' }));
  fireEvent.click(await screen.findByRole('radio', { name: once }));
  const input = screen.getByLabelText(time + '*');
  expect(input).toBeRequired();
  expect(input.closest('.form-field')?.querySelector('label .required-marker')).toHaveTextContent('*');
  fireEvent.change(input, { target: { value: '2001-01-01T12:00' } });
  expect(screen.getByText(message).closest('.toast-error')).toBeVisible();
  expect(input.closest('form')).not.toHaveTextContent(message);
  expect(input).toHaveAttribute('aria-invalid', 'true');
  await act(async () => { await sleep(AUTO_SAVE_DELAY_MS + 100); });
  expect(api.updateTask).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: '2099-01-01T12:00' } });
  expect(screen.queryByText(message)).not.toBeInTheDocument();
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledTimes(1));
});

test('a time rejected by the server is shown in the current language', async () => {
  localStorage.setItem('weiagent-locale', 'zh');
  useScheduled();
  vi.mocked(api.updateTask).mockRejectedValueOnce(new Error('invalid request: choose a future execution time'));
  mount({ agents: taskAgents });
  fireEvent.click(await screen.findByRole('button', { name: '打开任务：Prepare the lesson' }));
  fireEvent.click(await screen.findByRole('radio', { name: '仅一次' }));
  expect((await screen.findByText('执行时间必须晚于当前时间。')).closest('.toast-error')).toBeVisible();
  expect(screen.queryByText(/invalid request/)).not.toBeInTheDocument();
});

test('a new manual task waits for explicit creation and a valid executor', async () => {
  mount({ agents: taskAgents });
  fireEvent.click(screen.getByRole('button', { name: /^Manual runs/ }));
  fireEvent.click(screen.getByRole('button', { name: 'New manual task' }));
  const create = screen.getByRole('button', { name: 'Create task' });
  fireEvent.change(screen.getByRole('textbox', { name: 'Title' }), { target: { value: 'Inspect configuration' } });
  expect(create).toBeDisabled();
  fireEvent.change(screen.getByRole('combobox', { name: 'Executor' }), { target: { value: 'agent-a' } });
  expect(screen.queryByRole('radiogroup')).toBeNull();
  expect(api.createTask).not.toHaveBeenCalled();
  fireEvent.click(create);
  await waitFor(() => expect(api.createTask).toHaveBeenCalledWith(expect.objectContaining({
    title: 'Inspect configuration', kind: 'manual', executor_agent_id: 'agent-a', schedule: null,
  })));
  expect(api.runTask).not.toHaveBeenCalled();
});

test('manual tasks run in the selected conversation without creating a schedule', async () => {
  vi.mocked(api.readTask).mockResolvedValueOnce(task).mockResolvedValue({ ...task, execution_conversation_id: 'lesson' });
  vi.mocked(api.listConversations).mockResolvedValue([{
    id: 'lesson', agent_id: 'agent-a', title: 'Lesson review', message_count: 1,
    is_pinned: false, created_at: task.created_at, updated_at: task.updated_at,
  }]);
  mount({ agents: taskAgents });
  await openTask();
  const context = screen.getByLabelText('Run in');
  expect(context).toHaveDisplayValue('New conversation each time');
  const notification = screen.getByLabelText('Send run results to');
  expect(notification).toHaveValue('');
  expect(context.compareDocumentPosition(notification) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(notification.compareDocumentPosition(screen.getByLabelText('Execution instructions')) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  await within(context).findByRole('option', { name: 'Lesson review' });
  fireEvent.change(context, { target: { value: 'lesson' } });
  fireEvent.click(screen.getByRole('button', { name: 'Back to tasks' }));
  await openTask();
  await waitFor(() => expect(screen.getByLabelText('Run in')).toHaveDisplayValue('Lesson review'));
  fireEvent.click(screen.getByRole('button', { name: 'Run now' }));
  await waitFor(() => expect(api.runTask).toHaveBeenCalledWith('1', { agent_id: 'agent-a', conversation_id: 'lesson' }));
  expect(api.updateTask).toHaveBeenCalledWith('1', expect.objectContaining({ execution_conversation_id: 'lesson' }));
});

test('manual execution saves the selected result channel before starting and can turn it off', async () => {
  mount({ agents: taskAgents });
  await openTask();
  const notification = screen.getByLabelText('Send run results to');
  expect(await within(notification).findByRole('option', { name: 'WeChat · ' + pausedChannel.name })).toBeDisabled();
  fireEvent.change(notification, { target: { value: familyChannel.id } });
  const execute = screen.getByRole('button', { name: 'Run now' });
  await waitFor(() => expect(execute).toBeEnabled());
  fireEvent.click(execute);
  await waitFor(() => expect(api.runTask).toHaveBeenCalledTimes(1));
  expect(api.updateTask).toHaveBeenCalledWith('1', expect.objectContaining({
    notify_channel_id: familyChannel.id, schedule: null,
  }));
  expect(api.updateTask).toHaveBeenCalledBefore(vi.mocked(api.runTask));
  await waitFor(() => expect(screen.getByLabelText('Send run results to')).toBeEnabled());
  fireEvent.change(screen.getByLabelText('Send run results to'), { target: { value: '' } });
  await waitFor(() => expect(api.updateTask).toHaveBeenLastCalledWith('1', expect.objectContaining({
    notify_channel_id: null, schedule: null,
  })));
});

test('changing executor resets the conversation and lists the new group chats', async () => {
  vi.mocked(api.listGroups).mockResolvedValue([chatGroup]);
  vi.mocked(api.listConversations).mockImplementation(async (scope) => [{
    id: scope + '-chat', agent_id: scope, title: scope + ' chat', message_count: 1,
    is_pinned: false, created_at: task.created_at, updated_at: task.updated_at,
  }]);
  mount({ agents: taskAgents });
  await openTask();
  await screen.findByRole('option', { name: 'agent-a chat' });
  fireEvent.change(screen.getByLabelText('Run in'), { target: { value: 'agent-a-chat' } });
  fireEvent.change(screen.getByRole('combobox', { name: 'Executor' }), { target: { value: 'group:group-a' } });
  const context = screen.getByLabelText('Run in');
  expect(context).toHaveValue('');
  expect(screen.queryByRole('option', { name: 'agent-a chat' })).not.toBeInTheDocument();
  await within(context).findByRole('option', { name: 'group:group-a chat' });
  fireEvent.change(context, { target: { value: 'group:group-a-chat' } });

  expect(context).toHaveValue('group:group-a-chat');
  fireEvent.click(screen.getByRole('button', { name: 'Run now' }));
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledWith('1', expect.objectContaining({
    executor_group_id: 'group-a',
    execution_conversation_id: 'group:group-a-chat',
  })));
});

test('switching a scheduled task to manual clears its schedule before running', async () => {
  const scheduled: AssistantTask = { ...task, schedule: {
    rule: { kind: 'interval', seconds: 3600 }, conversation_id: 'lesson', notify_channel_id: familyChannel.id,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([scheduled]);
  vi.mocked(api.readTask).mockResolvedValue(scheduled);
  mount({ agents: taskAgents });
  await openTask();
  const runNow = screen.getByRole('button', { name: 'Run now' });
  await waitFor(() => expect(runNow).toBeEnabled());
  expect(screen.getByRole('radio', { name: 'Fixed interval' })).toBeChecked();

  fireEvent.click(screen.getByRole('button', { name: 'Change type' }));
  fireEvent.click(screen.getByRole('menuitem', { name: /Convert to manual task/ }));
  const convert = await screen.findByRole('button', { name: 'Convert' });
  expect(screen.getByLabelText('Run in')).toHaveValue('lesson');
  expect(screen.getByLabelText('Send run results to')).toHaveValue(familyChannel.id);
  expect(api.updateTask).not.toHaveBeenCalled();
  vi.mocked(api.readTask).mockResolvedValue({ ...task, execution_conversation_id: 'lesson', notify_channel_id: familyChannel.id });
  fireEvent.click(convert);
  const execute = await screen.findByRole('button', { name: 'Run now' });
  await waitFor(() => expect(execute).toBeEnabled());
  fireEvent.click(execute);
  await waitFor(() => expect(api.runTask).toHaveBeenCalledWith('1', { agent_id: 'agent-a', conversation_id: 'lesson' }));
  expect(api.updateTask).toHaveBeenCalledWith('1', expect.objectContaining({ schedule: null, executor_agent_id: 'agent-a', notify_channel_id: familyChannel.id }));
  expect(api.updateTask).toHaveBeenCalledBefore(vi.mocked(api.runTask));
});

test('scheduled tasks keep execution options visible and retain the chosen channel until an executor is assigned', async () => {
  const unassigned: AssistantTask = { ...task, executor_agent_id: null, schedule: {
    rule: { kind: 'interval', seconds: 600 }, conversation_id: null, notify_channel_id: null,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([unassigned]);
  vi.mocked(api.readTask).mockResolvedValue(unassigned);
  mount({ agents: taskAgents });
  await openTask();
  const execution = within(screen.getByRole('form', { name: 'Task details' }));
  expect(execution.getByLabelText('Run in')).toBeDisabled();
  for (const name of ['Fixed interval', 'Calendar repeat', 'Once']) {
    fireEvent.click(screen.getByRole('radio', { name }));
    expect(execution.getByLabelText('Run in')).toBeDisabled();
    expect(execution.getByLabelText('Send run results to')).toBeEnabled();
    expect(execution.getByRole('button', { name: 'Run now' })).toBeDisabled();
  }
  const executor = screen.getByRole('combobox', { name: 'Executor' });
  const hint = 'Choose an agent or agent group.';
  expect(executor).toHaveAttribute('aria-invalid', 'true');
  expect(executor).toHaveAccessibleDescription(hint);
  expect(executor.closest('.form-field')?.querySelector('.form-field-heading small.task-field-warning')).toHaveTextContent(hint);
  await execution.findByRole('option', { name: 'WeChat · ' + familyChannel.name });
  fireEvent.change(execution.getByLabelText('Send run results to'), { target: { value: familyChannel.id } });
  await act(async () => { await sleep(AUTO_SAVE_DELAY_MS + 100); });
  expect(api.listConversations).not.toHaveBeenCalled();
  expect(api.updateTask).not.toHaveBeenCalled();
  fireEvent.change(executor, { target: { value: 'agent-a' } });
  expect(screen.queryByText(hint)).not.toBeInTheDocument();
  expect(execution.getByLabelText('Run in')).toBeEnabled();
  expect(api.listConversations).toHaveBeenCalledWith('agent-a');
  await waitFor(() => expect(api.updateTask).toHaveBeenCalled());
  expect(execution.getByLabelText('Send run results to')).toHaveValue(familyChannel.id);
  expect(vi.mocked(api.updateTask).mock.calls[0][1].schedule).toEqual({
    rule: { kind: 'once', at: expect.any(String) }, conversation_id: null, notify_channel_id: familyChannel.id,
  });
});

test('the schedule filter shows paused tasks and resumes without rewriting the rule', async () => {
  const paused: AssistantTask = { ...task, schedule: {
    rule: { kind: 'interval', seconds: 600 }, conversation_id: null, notify_channel_id: null, enabled: false,
  } };
  vi.mocked(api.listTasks).mockResolvedValue([paused]);
  vi.mocked(api.readTask).mockResolvedValue(paused);
  mount({ agents: taskAgents });
  fireEvent.click(screen.getByRole('button', { name: /^Automatic runs/ }));
  fireEvent.click(screen.getByRole('button', { name: 'Paused' }));
  const row = await screen.findByRole('listitem');
  expect(api.listTasks).toHaveBeenCalledWith(expect.objectContaining({ view: 'paused' }));
  expect(within(row).getByText('Paused')).toBeVisible();
  expect(within(row).queryByRole('checkbox')).toBeNull();
  await openTask();
  const toggle = await screen.findByRole('checkbox', { name: 'Enable schedule' });
  expect(toggle).not.toBeChecked();
  fireEvent.click(toggle);
  await waitFor(() => expect(api.updateTask).toHaveBeenCalledWith('1', { schedule_enabled: true }));
});

test('choosing a scheduled task carries the title into a draft and creates only after confirmation', async () => {
  mount({ agents: taskAgents });
  fireEvent.click(screen.getByRole('button', { name: /^Automatic runs/ }));
  fireEvent.click(screen.getByRole('button', { name: 'New scheduled task' }));
  fireEvent.change(screen.getByRole('textbox', { name: 'Title' }), { target: { value: 'Weekly review' } });
  fireEvent.change(screen.getByRole('combobox', { name: 'Executor' }), { target: { value: 'agent-a' } });
  fireEvent.click(screen.getByRole('radio', { name: 'Calendar repeat' }));
  fireEvent.change(screen.getByRole('combobox', { name: 'Frequency' }), { target: { value: 'weekly' } });
  fireEvent.change(screen.getByRole('combobox', { name: 'Day of week' }), { target: { value: '5' } });
  expect(api.createTask).not.toHaveBeenCalled();
  expect(api.updateTask).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole('button', { name: 'Create and enable' }));
  await waitFor(() => expect(api.createTask).toHaveBeenCalledWith(expect.objectContaining({
    kind: 'scheduled', title: 'Weekly review', executor_agent_id: 'agent-a',
    schedule: expect.objectContaining({ rule: expect.objectContaining({ expression: '0 9 * * 5' }) }),
  })));
});

test('leaving an unconfirmed conversion keeps the original schedule', async () => {
  useScheduled();
  mount();
  await openTask();
  const menu = screen.getByRole('button', { name: 'Change type' });
  await waitFor(() => expect(menu).toBeEnabled());
  fireEvent.click(menu);
  fireEvent.click(screen.getByRole('menuitem', { name: /Convert to manual task/ }));
  await screen.findByRole('button', { name: 'Convert' });
  expect(screen.queryByRole('radiogroup')).toBeNull();
  fireEvent.click(screen.getByRole('button', { name: 'Back to tasks' }));
  expect(await screen.findByRole('radio', { name: 'Fixed interval' })).toBeChecked();
  expect(api.updateTask).not.toHaveBeenCalled();
});

test('scheduled rows open details without a refresh button, leading badge or row controls', async () => {
  useScheduled();
  mount({ agents: taskAgents });
  fireEvent.click(screen.getByRole('button', { name: /^Automatic runs/ }));
  const row = await screen.findByRole('listitem');
  expect(screen.queryByRole('button', { name: 'Refresh tasks' })).toBeNull();
  expect(screen.getByRole('button', { name: 'New scheduled task' })).toBeVisible();
  expect(row.querySelector('.task-kind-icon')).toBeNull();
  expect(within(row).getAllByRole('button')).toHaveLength(1);
  expect(within(row).queryByRole('checkbox')).toBeNull();
  expect(row.querySelector('.task-plan-meta')).toBeVisible();
  await openTask();
  expect(screen.getByRole('region', { name: 'Runs' })).toBeVisible();
  expect(screen.getByRole('checkbox', { name: 'Pause schedule' })).toBeChecked();
  const execute = screen.getByRole('button', { name: 'Run now' });
  await waitFor(() => expect(execute).toBeEnabled());
  fireEvent.click(execute);
  await waitFor(() => expect(api.runTask).toHaveBeenCalledWith('1', { agent_id: 'agent-a' }));
  expect(api.updateTask).not.toHaveBeenCalled();
});
