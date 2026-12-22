import type {
  CodingAgentCapabilities,
  CodingAgentConnection,
  CodingAgentLogTail,
  CodingAgentRuntimeStatus,
  CodingAgentThread,
} from '../toolTypes';
import { request } from './client';

export function connectCodingAgent(url?: string, mcpServerId?: string | null): Promise<CodingAgentConnection> {
  return request<CodingAgentConnection>(
    '/api/tools/coding-agent/connect',
    {
      method: 'POST',
      body: JSON.stringify({ url: url?.trim() || null, mcp_server_id: mcpServerId ?? undefined }),
    },
    undefined,
    120000,
  );
}

export function readCodingAgentConnection(mcpServerId?: string | null): Promise<CodingAgentConnection | null> {
  const query = mcpServerId ? `?mcp_server_id=${encodeURIComponent(mcpServerId)}` : '';
  return request<CodingAgentConnection | null>(`/api/tools/coding-agent/connection${query}`, undefined, undefined, 60000);
}

export function readCodingAgentCapabilities(mcpServerId: string): Promise<CodingAgentCapabilities> {
  return request<CodingAgentCapabilities>(
    `/api/tools/coding-agent/capabilities?mcp_server_id=${encodeURIComponent(mcpServerId)}`,
    undefined,
    undefined,
    60000,
  );
}

export function readCodingAgentRuntime(): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>('/api/tools/coding-agent/runtime', undefined, undefined, 60000);
}

export function refreshCodingAgentRuntime(): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>('/api/tools/coding-agent/runtime/refresh', {
    method: 'POST',
  }, undefined, 60000);
}

export function installCodingAgentRuntime(): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>('/api/tools/coding-agent/runtime/install', {
    method: 'POST',
  }, undefined, 60000);
}

export function updateCodingAgentRuntime(): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>('/api/tools/coding-agent/runtime/update', {
    method: 'POST',
  }, undefined, 60000);
}

export function startCodingAgentRuntime(): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>('/api/tools/coding-agent/runtime/start', {
    method: 'POST',
  }, undefined, 120000);
}

export function stopCodingAgentRuntime(): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>('/api/tools/coding-agent/runtime/stop', {
    method: 'POST',
  }, undefined, 60000);
}

export function installCodingAgentProvider(driver: string): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>(
    `/api/tools/coding-agent/providers/${encodeURIComponent(driver)}/install`,
    { method: 'POST' },
    undefined,
    60000,
  );
}

export function loginCodingAgentProvider(driver: string): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>(
    `/api/tools/coding-agent/providers/${encodeURIComponent(driver)}/login`,
    { method: 'POST' },
    undefined,
    60000,
  );
}

export function logoutCodingAgentProvider(driver: string): Promise<CodingAgentRuntimeStatus> {
  return request<CodingAgentRuntimeStatus>(
    `/api/tools/coding-agent/providers/${encodeURIComponent(driver)}/logout`,
    { method: 'POST' },
    undefined,
    60000,
  );
}

export function readCodingAgentLogs(limit = 200): Promise<CodingAgentLogTail> {
  return request<CodingAgentLogTail>(`/api/tools/coding-agent/logs?limit=${limit}`);
}

export function createCodingAgentProject(
  mcpServerId: string,
  title: string,
  workspaceRoot: string,
): Promise<CodingAgentCapabilities> {
  return request<CodingAgentCapabilities>('/api/tools/coding-agent/projects', {
    method: 'POST',
    body: JSON.stringify({
      mcp_server_id: mcpServerId,
      title,
      workspace_root: workspaceRoot,
      create_workspace_root_if_missing: true,
    }),
  }, undefined, 120000);
}

export function listCodingAgentThreads(
  mcpServerId: string,
  projectId?: string | null,
  limit = 20,
): Promise<CodingAgentThread[]> {
  const project = projectId?.trim()
    ? `&project_id=${encodeURIComponent(projectId.trim())}`
    : '';
  return request<CodingAgentThread[]>(
    `/api/tools/coding-agent/threads?mcp_server_id=${encodeURIComponent(mcpServerId)}&limit=${limit}${project}`,
    undefined,
    undefined,
    60000,
  );
}

export function interruptCodingAgentThread(
  mcpServerId: string,
  threadId: string,
): Promise<{ thread_id: string; status: string }> {
  return request<{ thread_id: string; status: string }>(
    `/api/tools/coding-agent/threads/${encodeURIComponent(threadId)}/interrupt?mcp_server_id=${encodeURIComponent(mcpServerId)}`,
    { method: 'POST' },
    undefined,
    60000,
  );
}
