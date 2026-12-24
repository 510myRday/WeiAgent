import { executorValue, parseTaskExecutor } from '../../utils/executor';
import type { AssistantTask, RunTaskPayload, UpdateTaskPayload } from '../../types';

export const TASK_PAGE_SIZE = 100;
export const TASK_TITLE_LIMIT = 200;

export function toLocalInput(value: string | null): string {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (part: number) => String(part).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

export function fromLocalInput(value: string): string | null {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date.toISOString();
}

export function formatTaskTime(value: string, locale: string): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return new Intl.DateTimeFormat(locale === 'zh' ? 'zh-CN' : 'en-US', {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
  }).format(date);
}

export function activeTaskSchedule(task: AssistantTask) {
  return task.status === 'open' && task.schedule?.enabled !== false ? task.schedule : null;
}

export function taskExecutorValue(task: AssistantTask): string {
  return executorValue(task.executor_agent_id, task.executor_group_id);
}

export function taskRunPayload(executorValue: string): RunTaskPayload {
  const executor = parseTaskExecutor(executorValue);
  if (!executor) return {};
  return executor.kind === 'group' ? { group_id: executor.id } : { agent_id: executor.id };
}

export function taskDraft(task: AssistantTask) {
  return {
    title: task.title,
    notes: task.notes,
    executor: taskExecutorValue(task),
    instruction: task.default_instruction,
    schedule: task.schedule ?? null,
  };
}
export type TaskDraft = ReturnType<typeof taskDraft>;

export function taskPayload(draft: TaskDraft): UpdateTaskPayload {
  const executor = parseTaskExecutor(draft.executor);
  return {
    title: draft.title.trim(), notes: draft.notes,
    executor_agent_id: executor?.kind === 'agent' ? executor.id : null,
    executor_group_id: executor?.kind === 'group' ? executor.id : null,
    default_instruction: draft.instruction,
    schedule: draft.schedule ? {
      rule: draft.schedule.rule,
      conversation_id: draft.schedule.conversation_id,
      notify_channel_id: draft.schedule.notify_channel_id,
    } : null,
  };
}
