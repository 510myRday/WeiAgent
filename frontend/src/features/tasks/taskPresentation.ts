import { executorValue, parseTaskExecutor } from '../../utils/executor';
import type { AssistantTask, CreateTaskPayload, RunTaskPayload, TaskKind, TaskRule, TaskSchedule } from '../../types';

export const TASK_PAGE_SIZE = 100;
export const TASK_TITLE_LIMIT = 200;

export function toLocalInput(value: string | null, withSeconds = false): string {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (part: number) => String(part).padStart(2, '0');
  const local = `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
  return withSeconds ? `${local}:${pad(date.getSeconds())}` : local;
}

export function fromLocalInput(value: string): string | null {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date.toISOString();
}

export function formatTaskTime(value: string, locale: string, withSeconds = false): string {
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return new Intl.DateTimeFormat(locale === 'zh' ? 'zh-CN' : 'en-US', {
    month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit',
    second: withSeconds ? '2-digit' : undefined,
  }).format(date);
}

export function taskKind(task: AssistantTask): TaskKind {
  return task.kind ?? (task.schedule ? 'scheduled' : 'manual');
}

export function activeTaskSchedule(task: AssistantTask) {
  return task.status === 'open' && task.schedule?.enabled !== false ? task.schedule : null;
}

export function defaultRule(kind: TaskRule['kind']): TaskRule {
  if (kind === 'once') return { kind, at: new Date(Math.ceil((Date.now() + 3600000) / 60000) * 60000).toISOString() };
  if (kind === 'interval') return { kind, seconds: 600 };
  const offset = -new Date().getTimezoneOffset();
  const pad = (n: number) => String(n).padStart(2, '0');
  const timezone = (offset < 0 ? '-' : '+') + pad(Math.floor(Math.abs(offset) / 60)) + ':' + pad(Math.abs(offset) % 60);
  return { kind: 'cron', expression: '0 9 * * *', timezone };
}

export function taskNotificationId(task: AssistantTask) {
  return task.schedule ? task.schedule.notify_channel_id : task.notify_channel_id ?? null;
}

export function setupTask(kind: TaskKind, title: string, source?: AssistantTask): AssistantTask {
  const notification = source ? taskNotificationId(source) : null;
  const conversation = source?.schedule?.conversation_id ?? source?.execution_conversation_id ?? null;
  return {
    seq: 0, title, notes: '', source: 'web', source_conversation_id: null, source_channel_id: null,
    created_at: '', updated_at: '', ...source, kind, status: 'open', completed_at: null,
    executor_agent_id: source?.executor_agent_id ?? null,
    executor_group_id: source?.executor_group_id ?? null,
    default_instruction: source?.default_instruction ?? '',
    execution_conversation_id: kind === 'manual' ? conversation : null,
    notify_channel_id: kind === 'manual' ? notification : null,
    schedule: kind === 'scheduled' ? {
      rule: defaultRule('once'),
      conversation_id: conversation, notify_channel_id: notification,
    } : null,
  };
}

export function taskExecutorValue(task: AssistantTask): string {
  return executorValue(task.executor_agent_id, task.executor_group_id);
}

export function taskRunPayload(executorValue: string, conversationId: string | null): RunTaskPayload {
  const executor = parseTaskExecutor(executorValue);
  if (!executor) return {};
  const target = executor.kind === 'group' ? { group_id: executor.id } : { agent_id: executor.id };
  return conversationId ? { ...target, conversation_id: conversationId } : target;
}

// Only a deliberate timing edit may send a next_at override. A polled next_at
// can already be stale when the user saves an unrelated change.
export type EditableSchedule = TaskSchedule & { intervalAt?: string };

export function taskDraft(task: AssistantTask) {
  const schedule: EditableSchedule | null = task.schedule ?? null;
  return {
    kind: taskKind(task),
    conversation: task.execution_conversation_id ?? null,
    notification: task.notify_channel_id ?? null,
    title: task.title,
    notes: task.notes,
    executor: taskExecutorValue(task),
    instruction: task.default_instruction,
    schedule,
  };
}
export type TaskDraft = ReturnType<typeof taskDraft>;

export function taskPayload(draft: TaskDraft): CreateTaskPayload {
  const executor = parseTaskExecutor(draft.executor);
  return {
    kind: draft.kind,
    execution_conversation_id: draft.kind === 'manual' ? draft.conversation : null,
    notify_channel_id: draft.kind === 'manual' ? draft.notification : null,
    title: draft.title.trim(), notes: draft.notes,
    executor_agent_id: executor?.kind === 'agent' ? executor.id : null,
    executor_group_id: executor?.kind === 'group' ? executor.id : null,
    default_instruction: draft.instruction,
    schedule: draft.schedule ? {
      rule: draft.schedule.rule,
      ...(draft.schedule.rule.kind === 'interval' && draft.schedule.intervalAt !== undefined
        ? { next_at: draft.schedule.intervalAt } : {}),
      conversation_id: draft.schedule.conversation_id,
      notify_channel_id: draft.schedule.notify_channel_id,
    } : null,
  };
}
