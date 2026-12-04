import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import type { ScheduledTask } from '../../types';
import * as api from '../../api';
import { SchedulingPanel } from './SchedulingPanel';

vi.mock('../../api', () => ({
  createScheduledTask: vi.fn(), deleteHeartbeat: vi.fn(), deleteScheduledTask: vi.fn(),
  listConversations: vi.fn(), listHeartbeats: vi.fn(), listHeartbeatExecutions: vi.fn(),
  listScheduledTaskExecutions: vi.fn(), listScheduledTasks: vi.fn(), runHeartbeat: vi.fn(),
  runScheduledTask: vi.fn(), setHeartbeat: vi.fn(), setHeartbeatEnabled: vi.fn(),
  setScheduledTaskEnabled: vi.fn(), updateScheduledTask: vi.fn(),
}));

const task: ScheduledTask = {
  id: 'task-a', agent_id: 'agent-a', prompt: 'Original task', schedule_expr: '0 9 * * *', timezone_offset: '+08:00',
  enabled: false, source_conversation_id: null, next_run_at: '2099-01-01T01:00:00Z',
  last_run_at: null, last_status: null, last_error: null, active_execution_id: null,
  latest_execution_conversation_id: null, created_at: '', updated_at: '',
};
function mount() {
  return render(<I18nProvider><FeedbackProvider><SchedulingPanel agents={[]} providers={[]} onOpenMain={() => {}} onBackToList={() => {}} onOpenConversation={() => {}} /></FeedbackProvider></I18nProvider>);
}
beforeEach(() => {
  vi.clearAllMocks(); sessionStorage.clear(); localStorage.setItem('weiagent-locale', 'en');
  vi.mocked(api.listScheduledTasks).mockResolvedValue([task]);
  vi.mocked(api.listHeartbeats).mockResolvedValue([]);
  vi.mocked(api.listScheduledTaskExecutions).mockResolvedValue([]);
  vi.mocked(api.runScheduledTask).mockResolvedValue(task);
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

test('execution history failures have a retry instead of an empty history claim', async () => {
  vi.mocked(api.listScheduledTaskExecutions).mockRejectedValue(new Error('offline'));
  mount();
  fireEvent.click(await screen.findByRole('button', { name: /Original task/ }));
  expect(await screen.findByRole('button', { name: 'Retry' })).toBeVisible();
});
