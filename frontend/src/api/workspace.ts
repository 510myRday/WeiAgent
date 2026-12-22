import type {
  Agent,
  AgentProfile,
  AgentWorkspace,
  AppSettings,
  CreateAgentPayload,
  FetchProviderModelsPayload,
  LlmLogDetail,
  LlmLogListPage,
  ModelProvider,
  ModelProviderPayload,
  IpProxy,
  IpProxyImportEntry,
  IpProxyImportResult,
  IpProxyPayload,
  UpdateAgentProfilePayload,
  UpdateAgentPayload,
} from '../types';
import type { ListLlmLogsParams } from '../toolTypes';
import { request } from './client';

export function readSettings(): Promise<AppSettings> {
  return request<AppSettings>('/api/settings');
}

export function updateSettings(payload: AppSettings): Promise<AppSettings> {
  return request<AppSettings>('/api/settings', {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export function listModelProviders(): Promise<ModelProvider[]> {
  return request<ModelProvider[]>('/api/model-providers');
}

export function createModelProvider(payload: ModelProviderPayload): Promise<ModelProvider> {
  return request<ModelProvider>('/api/model-providers', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function updateModelProvider(
  providerId: string,
  payload: Partial<ModelProviderPayload>,
): Promise<ModelProvider> {
  return request<ModelProvider>(`/api/model-providers/${encodeURIComponent(providerId)}`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export function deleteModelProvider(providerId: string): Promise<void> {
  return request<void>(`/api/model-providers/${encodeURIComponent(providerId)}`, {
    method: 'DELETE',
  });
}

export function fetchModels(providerId: string): Promise<string[]> {
  return request<string[]>(`/api/model-providers/${encodeURIComponent(providerId)}/models`);
}

export function fetchModelsForProvider(payload: FetchProviderModelsPayload): Promise<string[]> {
  return request<string[]>('/api/model-providers/models', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function listAgents(): Promise<Agent[]> {
  return request<Agent[]>('/api/agents');
}

export function createAgent(payload: CreateAgentPayload): Promise<Agent> {
  return request<Agent>('/api/agents', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function updateAgent(agentId: string, payload: UpdateAgentPayload): Promise<Agent> {
  return request<Agent>(`/api/agents/${encodeURIComponent(agentId)}`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export function deleteAgent(agentId: string): Promise<void> {
  return request<void>(`/api/agents/${encodeURIComponent(agentId)}`, {
    method: 'DELETE',
  });
}

export function readAgentWorkspace(agentId: string): Promise<AgentWorkspace> {
  return request<AgentWorkspace>(`/api/agents/${encodeURIComponent(agentId)}/workspace`);
}

export function updateAgentProfile(
  agentId: string,
  payload: UpdateAgentProfilePayload,
): Promise<AgentProfile> {
  return request<AgentProfile>(`/api/agents/${encodeURIComponent(agentId)}/profile`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export function listLlmLogs(params: ListLlmLogsParams = {}, signal?: AbortSignal): Promise<LlmLogListPage> {
  const search = new URLSearchParams();
  if (params.offset != null) search.set('offset', String(params.offset));
  if (params.limit != null) search.set('limit', String(params.limit));
  if (params.agentId) search.set('agent_id', params.agentId);
  if (params.agentName) search.set('agent_name', params.agentName);
  if (params.providerName) search.set('provider_name', params.providerName);
  if (params.modelId) search.set('model_id', params.modelId);
  if (params.q) search.set('q', params.q);
  if (params.since) search.set('since', params.since);
  if (params.until) search.set('until', params.until);
  if (params.status) search.set('status', params.status);
  if (params.isCompaction != null) search.set('is_compaction', String(params.isCompaction));
  const query = search.toString();
  return request<LlmLogListPage>(query ? `/api/llm-logs?${query}` : '/api/llm-logs', { signal });
}

export function getLlmLog(logId: string, signal?: AbortSignal): Promise<LlmLogDetail> {
  return request<LlmLogDetail>(`/api/llm-logs/${logId}`, { signal });
}

export function listIpProxies(): Promise<IpProxy[]> {
  return request<IpProxy[]>('/api/ip-proxies');
}

export function createIpProxy(payload: IpProxyPayload): Promise<IpProxy> {
  return request<IpProxy>('/api/ip-proxies', {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function updateIpProxy(id: string, payload: Partial<IpProxyPayload>): Promise<IpProxy> {
  return request<IpProxy>(`/api/ip-proxies/${encodeURIComponent(id)}`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export function deleteIpProxy(id: string): Promise<void> {
  return request<void>(`/api/ip-proxies/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export function importIpProxies(
  entries: IpProxyImportEntry[],
  enabled: boolean,
): Promise<IpProxyImportResult> {
  return request<IpProxyImportResult>('/api/ip-proxies/import', {
    method: 'POST',
    body: JSON.stringify({ entries, enabled }),
  });
}

export function testIpProxy(id: string): Promise<IpProxy> {
  return request<IpProxy>(`/api/ip-proxies/${encodeURIComponent(id)}/test`, { method: 'POST' }, undefined, 30000);
}
