import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import type { Agent, ChatGroup, GroupDispatch, ImageAttachment } from '../../types';
import { saveGroup, readConversationMessages } from '../../api';
import { GroupAvatar, GroupEditor, GroupCollaborationPanel, GroupExecutionPreview, GroupTaskAttachments, GroupTaskCard, GroupTaskDialog } from './GroupChat';

vi.mock('../../api', () => ({ saveGroup: vi.fn(), readConversationMessages: vi.fn() }));
const agents: Agent[] = [
  { id: 'main', name: 'Coordinator', description: '', is_builtin: true, avatar_icon: 'crown', avatar_color: '#2563eb', model_provider_id: 'provider', model_id: 'model', created_at: '', updated_at: '' },
  { id: 'member', name: 'Researcher', description: 'Research tasks', is_builtin: false, avatar_icon: 'bot', avatar_color: '#22c55e', model_provider_id: 'provider', model_id: 'model', created_at: '', updated_at: '' },
];
beforeEach(() => { sessionStorage.clear(); localStorage.setItem('weiagent-locale', 'en'); vi.clearAllMocks(); });

function wrap(children: React.ReactNode) {
  return render(<I18nProvider><FeedbackProvider>{children}</FeedbackProvider></I18nProvider>);
}

function clickButton(name: string) {
  fireEvent.click(screen.getByRole('button', { name }));
}

test('requires a lead agent and at least one separate subagent, including the built-in agent', async () => {
  const onSaved = vi.fn();
  const payload = { name: 'Product team', coordinator_agent_id: 'member', member_ids: ['main'] };
  vi.mocked(saveGroup).mockResolvedValue({ id: 'group', ...payload, created_at: '', updated_at: '' });
  wrap(<GroupEditor open agents={agents} onSaved={onSaved} onClose={vi.fn()} />);
  const create = screen.getByRole('button', { name: 'Create group' });
  expect(screen.queryByText('Researcher')).not.toBeInTheDocument();
  fireEvent.change(screen.getByRole('textbox', { name: 'Group name' }), { target: { value: 'Product team' } });
  clickButton('Choose subagents');
  fireEvent.click(screen.getByRole('checkbox', { name: /Researcher/ }));
  clickButton('Confirm');
  expect(create).toBeDisabled();
  clickButton('Choose lead agent');
  const lead = within(screen.getByRole('radiogroup', { name: 'Choose lead agent' }));
  expect(lead.getAllByRole('radio')).toHaveLength(agents.length);
  expect(lead.queryByRole('radio', { checked: true })).toBeNull();
  fireEvent.click(lead.getByText('Researcher'));
  clickButton('Confirm');
  expect(screen.getByText('Research tasks')).toBeVisible();
  expect(screen.getByText('Researcher').closest('li')?.querySelector('.avatar-artwork')).toBeInTheDocument();
  expect(screen.getByText('Subagents · 0 selected')).toBeVisible();
  expect(create).toBeDisabled();
  clickButton('Choose subagents');
  expect(screen.queryByRole('checkbox', { name: /Researcher/ })).toBeNull();
  fireEvent.click(screen.getByRole('checkbox', { name: 'Coordinator' }));
  clickButton('Confirm');
  fireEvent.click(create);
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(saveGroup).toHaveBeenCalledWith(payload, undefined);
});

test('creating a group starts empty even after a saved session draft or a cancelled creation', () => {
  sessionStorage.setItem('weiagent:session:group-drafts', JSON.stringify({
    new: { name: 'Previous team', coordinatorId: 'main', members: ['member'] },
  }));
  const editor = (open: boolean) => (
    <I18nProvider><FeedbackProvider>
      <GroupEditor open={open} agents={agents} onSaved={vi.fn()} onClose={vi.fn()} />
    </FeedbackProvider></I18nProvider>
  );
  const { rerender } = render(editor(true));
  function expectEmptyGroup() {
    expect(screen.getByRole('textbox', { name: 'Group name' })).toHaveValue('');
    expect(screen.getByRole('button', { name: 'Choose lead agent' })).toBeVisible();
    expect(screen.getByText('Subagents · 0 selected')).toBeVisible();
    expect(screen.queryByRole('listitem')).toBeNull();
    expect(screen.getByRole('button', { name: 'Create group' })).toBeDisabled();
  }
  expectEmptyGroup();
  fireEvent.change(screen.getByRole('textbox', { name: 'Group name' }), { target: { value: 'Team' } });
  clickButton('Choose lead agent');
  fireEvent.click(screen.getByRole('radio', { name: 'Coordinator' }));
  clickButton('Confirm');
  clickButton('Choose subagents');
  fireEvent.click(screen.getByRole('checkbox', { name: /Researcher/ }));
  clickButton('Confirm');
  expect(screen.getByRole('button', { name: 'Create group' })).toBeEnabled();
  clickButton('Cancel');
  rerender(editor(false));
  rerender(editor(true));
  expectEmptyGroup();
});

test('changes the lead in settings and retains other subagents across draft restoration', async () => {
  const allAgents = [...agents, { ...agents[1], id: 'writer', name: 'Writer' }];
  const group: ChatGroup = { id: 'team', name: 'Team', coordinator_agent_id: 'member', member_ids: ['main', 'writer'], created_at: '', updated_at: '' };
  const onSaved = vi.fn();
  const editor = <GroupEditor open group={group} agents={allAgents} onSaved={onSaved} onClose={vi.fn()} />;
  const view = wrap(editor);
  clickButton('Change lead agent');
  expect(screen.getByRole('radio', { name: /Researcher/ })).toBeChecked();
  fireEvent.click(screen.getByRole('radio', { name: 'Coordinator' }));
  clickButton('Confirm');
  clickButton('Edit subagents');
  expect(screen.getByRole('checkbox', { name: /Researcher/ })).not.toBeChecked();
  fireEvent.click(screen.getByRole('checkbox', { name: /Researcher/ }));
  clickButton('Confirm');
  clickButton('Change lead agent');
  fireEvent.click(screen.getByRole('radio', { name: /Writer/ }));
  clickButton('Confirm');
  view.unmount();
  wrap(editor);
  expect(within(screen.getByRole('region', { name: 'Lead agent' })).getByText('Writer')).toBeVisible();
  expect(within(screen.getByRole('region', { name: 'Subagents · 1 selected' })).getByText('Researcher')).toBeVisible();
  expect(screen.queryByText('Coordinator')).not.toBeInTheDocument();
  const payload = { name: 'Team', coordinator_agent_id: 'writer', member_ids: ['member'] };
  vi.mocked(saveGroup).mockResolvedValue({ ...group, ...payload });
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(saveGroup).toHaveBeenCalledWith(payload, 'team');
});

test('only shows current members in settings and discards cancelled picker edits', () => {
  const allAgents = [...agents, { ...agents[1], id: 'writer', name: 'Writer' }];
  const group: ChatGroup = { id: 'team', name: 'Team', coordinator_agent_id: 'main', member_ids: ['member'], created_at: '', updated_at: '' };
  wrap(<GroupEditor open group={group} agents={allAgents} onSaved={vi.fn()} onClose={vi.fn()} />);
  expect(screen.getAllByRole('listitem')).toHaveLength(2);
  expect(screen.queryByRole('radio')).not.toBeInTheDocument();
  expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
  expect(screen.queryByText('Writer')).not.toBeInTheDocument();
  clickButton('Change lead agent');
  fireEvent.click(screen.getByRole('radio', { name: /Writer/ }));
  clickButton('Cancel');
  clickButton('Edit subagents');
  fireEvent.click(screen.getByRole('checkbox', { name: /Writer/ }));
  fireEvent.keyDown(screen.getByRole('dialog'), { key: 'Escape' });
  expect(screen.getByRole('dialog', { name: 'Group settings' })).toBeVisible();
  expect(screen.queryByText('Writer')).not.toBeInTheDocument();
  expect(screen.getByText('Coordinator')).toBeVisible();
  expect(screen.getByText('Researcher')).toBeVisible();
});

test('allows selecting and saving a 33rd subagent', async () => {
  const subagents = Array.from({ length: 33 }, (_, i) => ({ ...agents[1], id: String(i), name: `Agent ${i + 1}` }));
  const ids = subagents.map((agent) => agent.id);
  const group: ChatGroup = { id: 'large', name: 'Team', coordinator_agent_id: 'main', member_ids: ids.slice(0, 32), created_at: '', updated_at: '' };
  const onSaved = vi.fn();
  vi.mocked(saveGroup).mockResolvedValue({ ...group, member_ids: ids });
  wrap(<GroupEditor open group={group} agents={[agents[0], ...subagents]} onSaved={onSaved} onClose={vi.fn()} />);

  expect(screen.queryByText('Agent 33')).not.toBeInTheDocument();
  clickButton('Edit subagents');
  expect(screen.getAllByRole('checkbox')).toHaveLength(33);
  fireEvent.change(screen.getByRole('textbox', { name: 'Search agents' }), { target: { value: 'Agent 33' } });
  expect(screen.getAllByRole('checkbox')).toHaveLength(1);
  fireEvent.click(screen.getByRole('checkbox', { name: /Agent 33/ }));
  clickButton('Confirm');
  expect(screen.getByText('Subagents · 33 selected')).toBeVisible();
  fireEvent.click(screen.getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(saveGroup).toHaveBeenCalledWith({ name: 'Team', coordinator_agent_id: 'main', member_ids: ids }, 'large');
});

test('drops group members that were deleted before saving', async () => {
  const onSaved = vi.fn();
  const group: ChatGroup = { id: 'group', name: 'Family', coordinator_agent_id: 'main', member_ids: ['deleted', 'member'], created_at: '', updated_at: '' };
  vi.mocked(saveGroup).mockResolvedValue(group);
  wrap(<GroupEditor open group={group} agents={agents} onSaved={onSaved} onClose={vi.fn()} />);
  const dialog = screen.getByRole('dialog');
  expect(within(dialog).getByText('Subagents · 1 selected')).toBeVisible();
  fireEvent.click(within(dialog).getByRole('button', { name: 'Save' }));
  await waitFor(() => expect(onSaved).toHaveBeenCalled());
  expect(saveGroup).toHaveBeenCalledWith({ name: 'Family', coordinator_agent_id: 'main', member_ids: ['member'] }, 'group');
});

function task(id: string, status: GroupDispatch['status']): GroupDispatch {
  return { id, group_id: 'g', conversation_id: 'c', child_conversation_id: 'child', agent_id: 'member', prompt: `Assignment ${id}`, direct: false, status, outcome: null, report: null, run_id: null, coordinator_run_id: null, created_at: '', updated_at: '' };
}

test('separates member execution from coordinator queue position and exposes cancellation', () => {
  const cancel = vi.fn(); const inspect = vi.fn(); const stop = vi.fn();
  const waiting = task('waiting', 'replied');
  wrap(<GroupCollaborationPanel agents={agents} tasks={[task('running', 'running'), task('processing', 'processing'), waiting, task('second', 'replied')]} onCancel={cancel} onInspect={inspect} onStop={stop} />);
  expect(screen.getByText('Running')).toBeVisible();
  expect(screen.getByText('Coordinator processing')).toBeVisible();
  expect(screen.getByText('Reported; waiting for coordinator' + ' \u00b7 Queue position 1')).toBeVisible();
  expect(screen.getByText('Reported; waiting for coordinator' + ' \u00b7 Queue position 2')).toBeVisible();
  fireEvent.click(screen.getAllByRole('button', { name: 'View execution' })[2]);
  expect(inspect).toHaveBeenCalledWith(waiting);
  fireEvent.click(screen.getAllByRole('button', { name: 'Cancel task' })[2]);
  expect(cancel).toHaveBeenCalledWith(waiting);
  fireEvent.click(screen.getByRole('button', { name: 'Stop collaboration' }));
  expect(stop).toHaveBeenCalledOnce();
});


test('keeps elapsed time moving for live tasks without replacing the task list', () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date('2026-12-03T00:00:00Z'));
  const running = { ...task('running', 'running'), created_at: '2026-12-03T00:00:00Z' };
  wrap(<GroupCollaborationPanel agents={agents} tasks={[running]} onCancel={vi.fn()} onInspect={vi.fn()} onStop={vi.fn()} />);
  expect(screen.getByText('0s elapsed')).toBeVisible();
  act(() => { vi.advanceTimersByTime(2000); });
  expect(screen.getByText('2s elapsed')).toBeVisible();
  vi.useRealTimers();
});

test('hides the live collaboration tray once no delegation is active', () => {
  const { container } = wrap(<GroupCollaborationPanel agents={agents} tasks={[task('done', 'done')]} onCancel={vi.fn()} onInspect={vi.fn()} onStop={vi.fn()} />);
  expect(container.querySelector('.group-collaboration')).toBeNull();
});

test('keeps the timeline status beside the member name and the prompt on its own line', () => {
  const running = { ...task('running', 'running'), prompt: 'Draw the revised poster' };
  const { container } = wrap(<GroupTaskCard task={running} agents={agents} onInspect={vi.fn()} onCancel={vi.fn()} />);
  const heading = container.querySelector('.group-task-heading');
  if (!heading) throw new Error('task heading missing');
  const name = within(heading as HTMLElement).getByText('Researcher');
  const status = within(heading as HTMLElement).getByText('Running');
  expect(name.compareDocumentPosition(status) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  expect(within(heading as HTMLElement).getByRole('button', { name: 'View execution' })).toBeVisible();
  expect(container.querySelector('.group-task-prompt')).toHaveTextContent('Draw the revised poster');
});

test('shows the real member tool execution in task details', async () => {
  vi.mocked(readConversationMessages).mockResolvedValue({ has_more: false, messages: [
    { id: 'assistant', agent_id: 'member', conversation_id: 'child', role: 'assistant', content: '', created_at: '2026-12-03T00:00:00Z', tool_calls: [{ id: 'call', type: 'function', function: { name: 'execute_terminal', arguments: JSON.stringify({ command: 'echo sample' }) } }] },
    { id: 'tool-result', agent_id: 'member', conversation_id: 'child', role: 'tool', content: JSON.stringify({ status: 'completed', stdout: 'sample output', exit_code: 0 }), tool_call_id: 'call', created_at: '2026-12-03T00:00:00Z' },
  ] });
  wrap(<GroupExecutionPreview task={task('finished', 'done')} />);
  fireEvent.click(await screen.findByText(/execute_terminal/));
  expect(await screen.findByText('sample output')).toBeVisible();
  expect(readConversationMessages).toHaveBeenCalledWith('child');
});

const referenceImage: ImageAttachment = {
  id: 'reference-1', name: 'poster.png', media_type: 'image/png', source_type: 'base64',
  data: 'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAFgwJ/lvJ3WQAAAABJRU5ErkJggg==',
};

test('shows reference image counts in both live and timeline task cards', () => {
  const delegated = { ...task('with-image', 'running'), attachments: [referenceImage] };
  const { container } = wrap(<><GroupTaskCard task={delegated} agents={agents} onInspect={vi.fn()} onCancel={vi.fn()} /><GroupCollaborationPanel agents={agents} tasks={[delegated]} onCancel={vi.fn()} onInspect={vi.fn()} onStop={vi.fn()} /></>);
  expect(container.querySelectorAll('.group-task-image-badge')).toHaveLength(2);
});

test('keeps execution history in the dialog header and groups task details into input, output, and tool sections', async () => {
  vi.mocked(readConversationMessages).mockResolvedValue({ has_more: false, messages: [] });
  const onOpenHistory = vi.fn();
  const detailed = {
    ...task('detail', 'done'),
    report: 'Poster is ready for review.',
    attachments: [referenceImage],
    created_at: '2026-12-03T00:00:00Z',
    updated_at: '2026-12-03T00:00:05Z',
  };
  wrap(<GroupTaskDialog open task={detailed} agents={agents} onClose={vi.fn()} onOpenHistory={onOpenHistory} />);

  const dialog = screen.getByRole('dialog');
  const historyButton = within(dialog).getByRole('button', { name: 'Open full execution history' });
  expect(historyButton.closest('.dialog-header')).not.toBeNull();
  expect(dialog.querySelector('.dialog-icon')).toBeNull();
  expect(dialog.querySelector('.dialog-heading p')).toBeNull();
  expect(dialog.querySelector('.dialog-footer')).toBeNull();
  expect(within(dialog).getByText('Assignment detail')).toBeVisible();
  expect(within(dialog).getByText('Poster is ready for review.')).toBeVisible();
  expect(within(dialog).getByText('Reference images: 1')).toBeVisible();
  expect(within(dialog).getByRole('heading', { name: 'Reference images' })).toBeVisible();
  expect(dialog.querySelectorAll('.group-task-detail-group')).toHaveLength(3);
  expect(within(dialog).getByRole('heading', { name: 'Input' })).toBeVisible();
  expect(within(dialog).getByRole('heading', { name: 'Output' })).toBeVisible();
  expect(within(dialog).getByRole('heading', { name: 'Tool activity' })).toBeVisible();
  expect(await within(dialog).findByText('No tools were called during this run.')).toBeVisible();
  expect(dialog.querySelectorAll('.group-task-detail-group-icon')).toHaveLength(3);
  expect(dialog.querySelector('.group-task-detail-group.is-input')).not.toBeNull();
  expect(dialog.querySelector('.group-task-detail-group.is-output')).not.toBeNull();
  expect(dialog.querySelector('.group-task-detail-group.is-tools')).not.toBeNull();
  expect(within(dialog).getByText('0 calls')).toBeVisible();

  fireEvent.click(historyButton);
  expect(onOpenHistory).toHaveBeenCalledWith(detailed);
});

test('shows images returned by a child agent when the report has no text', async () => {
  const generatedImage: ImageAttachment = {
    ...referenceImage,
    id: 'generated-result',
    name: 'generated-poster.png',
  };
  vi.mocked(readConversationMessages).mockResolvedValue({ has_more: false, messages: [{
    id: 'child-assistant',
    agent_id: 'member',
    conversation_id: 'child',
    role: 'assistant',
    content: '',
    status: 'done',
    created_at: '2026-12-03T00:00:05Z',
    attachments: [generatedImage],
  }] });
  const generated = {
    ...task('image-result', 'done'),
    outcome: 'completed' as const,
    report: 'Task finished without a text reply',
  };
  wrap(<GroupTaskDialog open task={generated} agents={agents} onClose={vi.fn()} onOpenHistory={vi.fn()} />);

  expect(await screen.findByRole('img', { name: 'generated-poster.png' })).toBeVisible();
  expect(screen.getByText('Result images: 1')).toBeVisible();
  expect(screen.getByRole('button', { name: 'Image preview: generated-poster.png' })).toBeVisible();
  expect(screen.getByText('Task finished without a text reply')).toHaveClass('is-placeholder');
});

test('renders delegated reference images in task details', async () => {
  wrap(<GroupTaskAttachments attachments={[referenceImage]} />);
  expect(screen.getByText('Reference images: 1')).toBeVisible();
  expect(await screen.findByRole('img', { name: 'poster.png' })).toHaveAttribute(
    'src',
    `data:image/png;base64,${referenceImage.source_type === 'base64' ? referenceImage.data : ''}`,
  );
});


test.each([1, 2, 3, 4, 7])('shows the total for a group of %i and at most four avatars', (total) => {
  const members: Agent[] = Array.from({ length: total - 1 }, (_, index) => ({
    ...agents[1],
    id: `member-${index + 2}`,
    name: `Member ${index + 2}`,
    avatar_icon: index % 2 === 0 ? 'sparkles' : 'star',
  }));
  const team: ChatGroup = {
    id: 'team', name: 'Family', coordinator_agent_id: 'main', member_ids: members.map((member) => member.id),
    created_at: '', updated_at: '',
  };
  const { container } = wrap(<GroupAvatar group={team} agents={[agents[0], ...members]} />);

  expect(container.querySelectorAll('.group-avatar-tile')).toHaveLength(Math.min(total, 4));
  expect(container.querySelector('.group-avatar')).toHaveClass('has-mosaic');
  expect(container.querySelector('.group-avatar small')?.textContent).toBe(String(total));
});


test('shares the muted agent avatar styling when no group is selected', () => {
  const { container } = wrap(<GroupAvatar />);
  expect(container.querySelector('.chat-avatar')).toHaveClass('avatar-muted');
  expect(container.querySelector('.group-avatar')).not.toBeInTheDocument();
});
