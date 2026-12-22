import type {
  McpAgentOverrides,
  McpAgentSettings,
  McpAuthState,
  McpServer,
  McpServerDraft,
  McpTransport,
} from '../toolTypes';
import { request } from './client';

export function listMcpServers(): Promise<McpServer[]> {
  return request<McpServer[]>('/api/tools/mcp');
}

export function getMcpServerSecrets(id: string): Promise<McpTransport> {
  return request<McpTransport>(`/api/tools/mcp/${encodeURIComponent(id)}/secrets`);
}

export function createMcpServer(draft: McpServerDraft): Promise<McpServer> {
  return request<McpServer>('/api/tools/mcp', { method: 'POST', body: JSON.stringify(draft) });
}

export function updateMcpServer(id: string, draft: McpServerDraft): Promise<McpServer> {
  return request<McpServer>(`/api/tools/mcp/${encodeURIComponent(id)}`, { method: 'PUT', body: JSON.stringify(draft) });
}

export function updateMcpServerEnabled(id: string, enabled: boolean): Promise<McpServer> {
  return request<McpServer>(`/api/tools/mcp/${encodeURIComponent(id)}/enabled`, {
    method: 'PUT',
    body: JSON.stringify({ enabled }),
  });
}

export function deleteMcpServer(id: string): Promise<void> {
  return request<void>(`/api/tools/mcp/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export function refreshMcpServer(id: string): Promise<McpServer> {
  return request<McpServer>(`/api/tools/mcp/${encodeURIComponent(id)}/refresh`, { method: 'POST' }, undefined, 180000);
}

export function testMcpServer(id: string): Promise<McpServer> {
  return request<McpServer>(`/api/tools/mcp/${encodeURIComponent(id)}/test`, { method: 'POST' }, undefined, 180000);
}

export function getMcpAuthState(id: string): Promise<McpAuthState> {
  return request<McpAuthState>(`/api/tools/mcp/${encodeURIComponent(id)}/auth`);
}

export function reauthorizeMcpServer(id: string): Promise<McpAuthState> {
  return request<McpAuthState>(`/api/tools/mcp/${encodeURIComponent(id)}/auth/reauthorize`, { method: 'POST' }, undefined, 130000);
}

export function clearMcpAuth(id: string): Promise<McpAuthState> {
  return request<McpAuthState>(`/api/tools/mcp/${encodeURIComponent(id)}/auth/clear`, { method: 'POST' });
}

export function updateMcpToolEnabled(serverId: string, toolName: string, enabled: boolean): Promise<McpServer> {
  return request<McpServer>(`/api/tools/mcp/${encodeURIComponent(serverId)}/tools/${encodeURIComponent(toolName)}`, {
    method: 'PUT',
    body: JSON.stringify({ enabled }),
  });
}

export function updateMcpToolsEnabled(serverId: string, toolNames: string[], enabled: boolean): Promise<McpServer> {
  return request<McpServer>(`/api/tools/mcp/${encodeURIComponent(serverId)}/tools`, {
    method: 'PUT',
    body: JSON.stringify({ tool_names: toolNames, enabled }),
  });
}

export function readAgentMcpConfig(agentId: string): Promise<McpAgentSettings> {
  return request<McpAgentSettings>(`/api/agents/${encodeURIComponent(agentId)}/mcp-config`);
}

export function updateAgentMcpConfig(agentId: string, overrides: McpAgentOverrides): Promise<McpAgentSettings> {
  return request<McpAgentSettings>(`/api/agents/${encodeURIComponent(agentId)}/mcp-config`, {
    method: 'PUT',
    body: JSON.stringify(overrides),
  });
}
