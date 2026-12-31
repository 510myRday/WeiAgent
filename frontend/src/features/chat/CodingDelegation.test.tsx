import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { expect, test, vi } from 'vitest';
import { answerDelegation, stopDelegation } from '../../api/codingAgent';
import { I18nProvider } from '../../i18n';
import type { CodingDelegation } from '../../toolTypes';
import type { UiMessageItem } from '../../types';
import { DelegationCard } from './CodingDelegation';
import { delegationsByReply } from './useDelegations';

vi.mock('../../api/codingAgent', () => ({
  answerDelegation: vi.fn(), stopDelegation: vi.fn(),
}));

const job: CodingDelegation = {
  id: 'j', agent_id: 'a', conversation_id: 'c', message_id: 'm',
  project: { id: 'repo', title: 'App' }, thread_id: 't', run_id: 'r',
  title: '检查构建', task: '检查构建', selection: { instanceId: 'work', model: 'test' },
  runtime_mode: 'approval-required', requests: [], status: 'running', revision: 1,
  created_at: '2026-11-01T00:00:00Z', updated_at: '2026-11-01T00:00:00Z', notified: false,
};

function show(value: Partial<CodingDelegation>) {
  const update = vi.fn();
  const onContinue = vi.fn();
  const current = { ...job, ...value };
  render(<I18nProvider><DelegationCard job={current} update={update} onContinue={onContinue} /></I18nProvider>);
  return { current, update, onContinue, user: userEvent.setup() };
}

test('collects multiple selections and custom text before answering the matching request', async () => {
  const { user, update, current } = show({
    status: 'needs_input',
    requests: [{ requestId: 'question', questions: [
      { id: 'platforms', header: '', question: '平台', multiSelect: true, minSelections: 2,
        options: [{ label: 'macOS', description: '' }, { label: 'Linux', description: '' }] },
      { id: 'extra', header: '', question: '其他要求', options: [] },
    ] }],
  });
  vi.mocked(answerDelegation).mockResolvedValue(job);
  await user.click(screen.getByText('macOS'));
  await user.click(screen.getByText('提交回答'));
  expect(answerDelegation).not.toHaveBeenCalled();
  await user.click(screen.getByText('Linux'));
  await user.type(screen.getByRole('textbox'), '保留日志');
  await user.click(screen.getByText('提交回答'));
  await waitFor(() => expect(update).toHaveBeenCalledWith(job));
  expect(answerDelegation).toHaveBeenCalledWith(current, 'question', { platforms: ['macOS', 'Linux'], extra: '保留日志' });
});

test('opens T3 for approvals and never auto-answers them', async () => {
  const open = vi.spyOn(window, 'open').mockReturnValue(null);
  const link = 'http://127.0.0.1:3773/threads/env/t';
  const { user } = show({ status: 'needs_approval', link });
  expect(screen.queryByText('提交回答')).toBeNull();
  await user.click(screen.getByText('前往 T3 Code 审批'));
  expect(open).toHaveBeenCalledWith(link, '_blank', 'noopener,noreferrer');
  open.mockRestore();
});

test('stops only after confirmation and keeps the intermediate status', async () => {
  const confirm = vi.spyOn(window, 'confirm').mockReturnValueOnce(false).mockReturnValueOnce(true);
  const { user, update } = show({});
  const stopping = { ...job, status: 'stopping' };
  vi.mocked(stopDelegation).mockResolvedValue(stopping);
  await user.click(screen.getByText('停止'));
  expect(stopDelegation).not.toHaveBeenCalled();
  await user.click(screen.getByText('停止'));
  await waitFor(() => expect(update).toHaveBeenCalledWith(stopping));
  confirm.mockRestore();
});

test('preserves the raw result and continues the original thread', async () => {
  const { current, user, onContinue } = show({ status: 'completed', result: 'raw <code>' });
  await user.click(screen.getByText('查看原始结果'));
  expect(screen.getByText('raw <code>')).toBeVisible();
  expect(screen.queryByText('停止')).toBeNull();
  await user.click(screen.getByText('继续此任务'));
  expect(onContinue).toHaveBeenCalledWith(current);
});

test('attaches live and completed tasks to the matching assistant reply, never the user', () => {
  const user: UiMessageItem = {
    id: 'm', clientId: 'm', role: 'user', content: '修复', agent_id: 'a', conversation_id: 'c', created_at: job.created_at,
  };
  const reply: UiMessageItem = {
    ...user, id: '', clientId: 'reply', role: 'assistant', status: 'streaming',
    blocks: [{ type: 'tool', tool: { call_id: 't3', name: 't3_code_delegate', status: 'running', arguments: {} } }],
  };
  const next = { ...user, id: 'next', clientId: 'next' };
  expect(delegationsByReply([user, next, reply], [job]).size).toBe(0);
  const live = delegationsByReply([user, reply, next], [job]);
  expect(live.has(user)).toBe(false);
  expect(live.get(reply)).toEqual([job]);

  const done = { ...job, status: 'completed', notified: true };
  const history: UiMessageItem = { ...reply, id: 'final', status: 'done',
    blocks: [{ type: 'tool', tool: { call_id: 't3', name: 't3_code_delegate', status: 'completed', arguments: {},
      result: { structured_content: { delegation_id: job.id } } } }],
  };
  expect(delegationsByReply([user, history], [done]).get(history)).toEqual([done]);
  expect(delegationsByReply([history], [done]).get(history)).toEqual([done]);
  const receipt = { ...history, id: 'summary', clientId: job.id, blocks: [] };
  const returned = delegationsByReply([user, history, next, receipt], [done]);
  expect(returned.size).toBe(1);
  expect(returned.get(receipt)).toEqual([done]);
});
