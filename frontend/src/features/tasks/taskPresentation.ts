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

export function isTaskOverdue(task: AssistantTask, now: number): boolean {
  return task.status !== 'done' && Boolean(task.due_at) && new Date(task.due_at!).getTime() < now;
}

export const GROUP_EXECUTOR_PREFIX = 'group:';

export type TaskExecutor = { kind: 'agent' | 'group'; id: string };

export function taskExecutorValue(task: AssistantTask): string {
  if (task.executor_group_id) return `${GROUP_EXECUTOR_PREFIX}${task.executor_group_id}`;
  return task.executor_agent_id ?? '';
}

/** Legacy drafts stored bare agent ids; prefixed values carry the executor kind. */
export function parseTaskExecutor(value: string): TaskExecutor | null {
  if (!value) return null;
  if (value.startsWith(GROUP_EXECUTOR_PREFIX)) {
    const id = value.slice(GROUP_EXECUTOR_PREFIX.length);
    return id ? { kind: 'group', id } : null;
  }
  return { kind: 'agent', id: value };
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
    dueAt: toLocalInput(task.due_at),
    remindAt: toLocalInput(task.remind_at),
    executor: taskExecutorValue(task),
    instruction: task.default_instruction,
  };
}
export type TaskDraft = ReturnType<typeof taskDraft>;

export function taskPayload(draft: TaskDraft): UpdateTaskPayload {
  const executor = parseTaskExecutor(draft.executor);
  return {
    title: draft.title.trim(), notes: draft.notes,
    due_at: fromLocalInput(draft.dueAt), remind_at: fromLocalInput(draft.remindAt),
    executor_agent_id: executor?.kind === 'agent' ? executor.id : null,
    executor_group_id: executor?.kind === 'group' ? executor.id : null,
    default_instruction: draft.instruction,
  };
}
