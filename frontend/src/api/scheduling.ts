import type {
  ConversationHeartbeat,
  ConversationHeartbeatExecution,
  ScheduledTask,
  ScheduledTaskExecution,
} from '../types';
import { request } from './client';
import { listExecutions } from './executionHistory';

export function listScheduledTasks(): Promise<ScheduledTask[]> {
  return request<ScheduledTask[]>('/api/cron');
}

type ScheduleExecutor = { agent_id: string; group_id?: never } | { group_id: string; agent_id?: never };

export function createScheduledTask(payload: ScheduleExecutor & {
  source_conversation_id?: string | null;
  notify_channel_id?: string | null;
  schedule: string;
  prompt: string;
  timezone_offset?: string | null;
}): Promise<ScheduledTask> {
  return request<ScheduledTask>('/api/cron', { method: 'POST', body: JSON.stringify(payload) });
}

export function updateScheduledTask(taskId: string, payload: Partial<ScheduleExecutor> & {
  notify_channel_id?: string | null;
  schedule?: string;
  prompt?: string;
  timezone_offset?: string;
}): Promise<ScheduledTask> {
  return request<ScheduledTask>(`/api/cron/${encodeURIComponent(taskId)}`, { method: 'PATCH', body: JSON.stringify(payload) });
}

export function setScheduledTaskEnabled(taskId: string, enabled: boolean): Promise<ScheduledTask> {
  return request<ScheduledTask>(`/api/cron/${encodeURIComponent(taskId)}/${enabled ? 'resume' : 'pause'}`, { method: 'POST' });
}

export function runScheduledTask(taskId: string): Promise<ScheduledTask> {
  return request<ScheduledTask>(`/api/cron/${encodeURIComponent(taskId)}/run`, { method: 'POST' });
}

export function deleteScheduledTask(taskId: string): Promise<void> {
  return request<void>(`/api/cron/${encodeURIComponent(taskId)}`, { method: 'DELETE' });
}

export function listScheduledTaskExecutions(taskId: string, limit: number, before?: string): Promise<ScheduledTaskExecution[]> {
  return listExecutions(`/api/cron/${encodeURIComponent(taskId)}/executions`, limit, before);
}

export function listHeartbeats(): Promise<ConversationHeartbeat[]> {
  return request<ConversationHeartbeat[]>('/api/heartbeats');
}

export function listHeartbeatExecutions(conversationId: string, limit: number, before?: string): Promise<ConversationHeartbeatExecution[]> {
  return listExecutions(`/api/conversations/${encodeURIComponent(conversationId)}/heartbeat/executions`, limit, before);
}

export function setHeartbeat(conversationId: string, payload: { conversation_id?: string; interval_seconds: number; prompt: string }): Promise<ConversationHeartbeat> {
  return request<ConversationHeartbeat>(`/api/conversations/${encodeURIComponent(conversationId)}/heartbeat`, { method: 'PUT', body: JSON.stringify(payload) });
}

export function setHeartbeatEnabled(conversationId: string, enabled: boolean): Promise<ConversationHeartbeat> {
  return request<ConversationHeartbeat>(`/api/conversations/${encodeURIComponent(conversationId)}/heartbeat/${enabled ? 'resume' : 'pause'}`, { method: 'POST' });
}

export function runHeartbeat(conversationId: string): Promise<ConversationHeartbeat> {
  return request<ConversationHeartbeat>(`/api/conversations/${encodeURIComponent(conversationId)}/heartbeat/run`, { method: 'POST' });
}

export function deleteHeartbeat(conversationId: string): Promise<void> {
  return request<void>(`/api/conversations/${encodeURIComponent(conversationId)}/heartbeat`, { method: 'DELETE' });
}
