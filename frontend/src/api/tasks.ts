import type {
  AssistantTask,
  AssistantTaskRun,
  AssistantTaskSettings,
  AssistantTaskSummary,
  AssistantTaskView,
  CreateTaskPayload,
  UpdateTaskPayload,
  RunTaskPayload,
  UpdateTaskSettingsPayload,
} from '../types';
import { request } from './client';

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

export function readTaskSettings(): Promise<AssistantTaskSettings> {
  return request('/api/tasks/settings');
}

export function updateTaskSettings(payload: UpdateTaskSettingsPayload): Promise<AssistantTaskSettings> {
  return request('/api/tasks/settings', { method: 'PUT', body: JSON.stringify(payload) });
}

export function runTask(id: string, payload: RunTaskPayload = {}): Promise<AssistantTaskRun> {
  return request(`/api/tasks/${encodeURIComponent(id)}/runs`, { method: 'POST', body: JSON.stringify(payload) });
}

export function listTaskRuns(id: string): Promise<AssistantTaskRun[]> {
  return request(`/api/tasks/${encodeURIComponent(id)}/runs`);
}

export function cancelTaskRun(taskId: string, runId: string): Promise<AssistantTaskRun> {
  return request(`/api/tasks/${encodeURIComponent(taskId)}/runs/${encodeURIComponent(runId)}/cancel`, { method: 'POST' });
}
