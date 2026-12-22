import type {
  AgentToolsConfig,
  AgentToolsOverrides,
  AgentToolsSettings,
  ApprovalDecision,
  EnvironmentRuntimeStatus,
  PickDirectoryResponse,
  RuntimeComponentKind,
  ToolProcessInfo,
  WebSearchKeyCheckResponse,
  WebSearchKeyDeleteResponse,
  WebSearchKeyImportResponse,
} from '../toolTypes';
import { request } from './client';

export function readToolDefaults(): Promise<AgentToolsConfig> {
  return request<AgentToolsConfig>('/api/tools/defaults');
}

export function updateToolDefaults(config: AgentToolsConfig): Promise<AgentToolsConfig> {
  return request<AgentToolsConfig>('/api/tools/defaults', {
    method: 'PUT',
    body: JSON.stringify(config),
  });
}

export function checkWebSearchKeys(
  sourceId: string,
  keyIndices: number[] = [],
  signal?: AbortSignal,
): Promise<WebSearchKeyCheckResponse> {
  return request<WebSearchKeyCheckResponse>(
    '/api/tools/web-search-keys/check',
    {
      method: 'POST',
      body: JSON.stringify({ source_id: sourceId, key_indices: keyIndices }),
      signal,
    },
    undefined,
    180000,
  );
}

export function importWebSearchKeys(
  sourceId: string,
  apiKeys: string[],
  apiKeyLabels: string[] = [],
): Promise<WebSearchKeyImportResponse> {
  return request<WebSearchKeyImportResponse>(
    '/api/tools/web-search-keys/import',
    {
      method: 'POST',
      body: JSON.stringify({ source_id: sourceId, api_keys: apiKeys, api_key_labels: apiKeyLabels }),
    },
  );
}

export function deleteWebSearchKey(
  sourceId: string,
  keyIndex: number,
  keyFingerprint?: string,
  keyHint?: string,
): Promise<WebSearchKeyDeleteResponse> {
  return request<WebSearchKeyDeleteResponse>(
    '/api/tools/web-search-keys/delete',
    {
      method: 'POST',
      body: JSON.stringify({
        source_id: sourceId,
        key_index: keyIndex,
        key_fingerprint: keyFingerprint,
        key_hint: keyHint,
      }),
    },
  );
}

export function readAgentToolsConfig(agentId: string): Promise<AgentToolsSettings> {
  return request<AgentToolsSettings>(`/api/agents/${encodeURIComponent(agentId)}/tools-config`);
}

export const AGENT_TOOLS_CONFIG_CHANGED_EVENT = 'weiagent:agent-tools-config-changed';

export async function updateAgentToolsConfig(
  agentId: string,
  config: AgentToolsOverrides,
): Promise<AgentToolsSettings> {
  const settings = await request<AgentToolsSettings>(`/api/agents/${encodeURIComponent(agentId)}/tools-config`, {
    method: 'PUT',
    body: JSON.stringify(config),
  });
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(AGENT_TOOLS_CONFIG_CHANGED_EVENT, {
      detail: { agentId },
    }));
  }
  return settings;
}

export function readEnvironmentRuntime(): Promise<EnvironmentRuntimeStatus> {
  return request<EnvironmentRuntimeStatus>('/api/tools/environment-runtime');
}

export function pickDirectory(initialDirectory?: string): Promise<PickDirectoryResponse> {
  return request<PickDirectoryResponse>(
    '/api/tools/pick-directory',
    {
      method: 'POST',
      body: JSON.stringify({ initial_directory: initialDirectory || null }),
    },
    undefined,
    15 * 60 * 1000,
  );
}

export function installEnvironmentComponent(component: RuntimeComponentKind): Promise<EnvironmentRuntimeStatus> {
  return request(`/api/tools/environment-runtime/${component}`, { method: 'POST' }, undefined, 15 * 60 * 1000);
}

export function refreshEnvironmentComponent(
  component: RuntimeComponentKind,
): Promise<EnvironmentRuntimeStatus> {
  return request<EnvironmentRuntimeStatus>(`/api/tools/environment-runtime/${component}/refresh`, {
    method: 'POST',
  });
}

export function approveToolCall(
  approvalId: string,
  agentId: string,
  decision: ApprovalDecision,
): Promise<{ status: string; message?: string }> {
  return request<{ status: string; message?: string }>('/api/tools/approve', {
    method: 'POST',
    body: JSON.stringify({ approval_id: approvalId, agent_id: agentId, decision }),
  });
}

export function listToolProcesses(agentId?: string): Promise<ToolProcessInfo[]> {
  const query = agentId ? `?agent_id=${encodeURIComponent(agentId)}` : '';
  return request<ToolProcessInfo[]>(`/api/tools/processes${query}`);
}

export function stopToolProcess(processId: string, agentId: string): Promise<ToolProcessInfo> {
  return request<ToolProcessInfo>(`/api/tools/processes/${encodeURIComponent(processId)}?agent_id=${encodeURIComponent(agentId)}`, {
    method: 'DELETE',
  });
}

export function writeTerminalSession(
  processId: string,
  agentId: string,
  data: string,
  closeStdin = false,
): Promise<ToolProcessInfo> {
  return request<ToolProcessInfo>(
    `/api/terminal/sessions/${encodeURIComponent(processId)}/input?agent_id=${encodeURIComponent(agentId)}`,
    {
      method: 'POST',
      body: JSON.stringify({ data, close_stdin: closeStdin }),
    },
  );
}

export function interruptTerminalSession(processId: string, agentId: string): Promise<ToolProcessInfo> {
  return request<ToolProcessInfo>(
    `/api/terminal/sessions/${encodeURIComponent(processId)}/interrupt?agent_id=${encodeURIComponent(agentId)}`,
    { method: 'POST' },
  );
}

export function resizeTerminalSession(
  processId: string,
  agentId: string,
  rows: number,
  cols: number,
): Promise<ToolProcessInfo> {
  return request<ToolProcessInfo>(
    `/api/terminal/sessions/${encodeURIComponent(processId)}/resize?agent_id=${encodeURIComponent(agentId)}`,
    {
      method: 'POST',
      body: JSON.stringify({ rows, cols }),
    },
  );
}
