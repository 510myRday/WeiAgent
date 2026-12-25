import type {
  AssistantTask,
  AssistantTaskRun,
  AssistantTaskSummary,
  AssistantTaskView,
  CreateTaskPayload,
  UpdateTaskPayload,
  RunTaskPayload,
} from '../types';
import { request } from './client';
import { listExecutions } from './executionHistory';

export function listTasks(params: { view?: AssistantTaskView; search?: string; limit?: number; offset?: number } = {}): Promise<AssistantTask[]> {
  const query = new URLSearchParams();
  if (params.view) query.set('view', params.view);
  if (params.search) query.set('search', params.search);
  if (params.limit !== undefined) query.set('limit', String(params.limit));
  if (params.offset !== undefined) query.set('offset', String(params.offset));
  const suffix = query.toString();
  return request(`/api/tasks${suffix ? `?${suffix}` : ''}`);
}

export function createTask(payload: CreateTaskPayload): Promise<AssistantTask> {
  return request('/api/tasks', { method: 'POST', body: JSON.stringify(payload) });
}

export function readTask(id: string): Promise<AssistantTask> {
  return request(`/api/tasks/${encodeURIComponent(id)}`);
}

export function updateTask(id: string, payload: UpdateTaskPayload): Promise<AssistantTask> {
  return request(`/api/tasks/${encodeURIComponent(id)}`, { method: 'PATCH', body: JSON.stringify(payload) });
}

export function deleteTask(id: string): Promise<void> {
  return request(`/api/tasks/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export function taskSummary(): Promise<AssistantTaskSummary> {
  return request('/api/tasks/summary');
}

export function runTask(id: string, payload: RunTaskPayload = {}): Promise<AssistantTaskRun> {
  return request(`/api/tasks/${encodeURIComponent(id)}/runs`, { method: 'POST', body: JSON.stringify(payload) });
}

export function listTaskRuns(id: string, limit: number, before?: string): Promise<AssistantTaskRun[]> {
  return listExecutions(`/api/tasks/${encodeURIComponent(id)}/runs`, limit, before);
}

export function cancelTaskRun(taskId: string, runId: string): Promise<AssistantTaskRun> {
  return request(`/api/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/cancel`, { method: 'POST' });
}
