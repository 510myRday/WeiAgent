import type {
  SkillChangeFeed,
  SkillContent,
  SkillImportTask,
  SkillOverrides,
  SkillSettings,
} from '../toolTypes';
import { request } from './client';

export function listSkills(): Promise<SkillSettings> {
  return request<SkillSettings>('/api/skills');
}

export function readSkillChanges(since: number): Promise<SkillChangeFeed> {
  return request<SkillChangeFeed>(`/api/skills/changes?since=${since}`);
}

export function importSkill(source: string, proxyId?: string, kind?: 'local' | 'network', groupId?: string): Promise<SkillImportTask> {
  return request<SkillImportTask>('/api/skills/import', {
    method: 'POST',
    body: JSON.stringify({
      source,
      proxy_id: proxyId,
      kind,
      group_id: groupId,
    }),
  });
}

export function listSkillImportTasks(): Promise<SkillImportTask[]> {
  return request<SkillImportTask[]>('/api/skills/import-tasks');
}

export function retrySkillImportTask(taskId: string): Promise<SkillImportTask> {
  return request<SkillImportTask>('/api/skills/import-tasks/' + encodeURIComponent(taskId) + '/retry', {
    method: 'POST',
  });
}

export function readSkillContent(name: string, path?: string): Promise<SkillContent> {
  const query = path ? `?path=${encodeURIComponent(path)}` : '';
  return request<SkillContent>(`/api/skills/${encodeURIComponent(name)}/content${query}`);
}

export function updateSkill(name: string): Promise<SkillImportTask> {
  return request<SkillImportTask>(`/api/skills/${encodeURIComponent(name)}/update`, {
    method: 'POST',
  });
}

export function createSkillGroup(name: string): Promise<SkillSettings> {
  return request<SkillSettings>('/api/skills/groups', {
    method: 'POST',
    body: JSON.stringify({ name }),
  });
}

export function renameSkillGroup(groupId: string, name: string): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/skills/groups/${encodeURIComponent(groupId)}`, {
    method: 'PATCH',
    body: JSON.stringify({ name }),
  });
}

export function deleteSkillGroup(groupId: string): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/skills/groups/${encodeURIComponent(groupId)}`, { method: 'DELETE' });
}

export function reorderSkillGroups(ids: string[]): Promise<SkillSettings> {
  return request<SkillSettings>('/api/skills/groups/order', {
    method: 'PUT',
    body: JSON.stringify({ ids }),
  });
}

export function assignSkillGroup(name: string, groupId: string | null): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/skills/${encodeURIComponent(name)}/group`, {
    method: 'PUT',
    body: JSON.stringify({ group_id: groupId }),
  });
}

export function reorderSkillGroupItems(groupId: string, skillNames: string[]): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/skills/groups/${encodeURIComponent(groupId)}/skills/order`, {
    method: 'PUT',
    body: JSON.stringify({ skill_names: skillNames }),
  });
}

export function updateSkillSettings(
  name: string,
  iconUrl: string | null,
  sourceUrl: string | null,
  iconProxyUrl: string | null,
  updateProxyUrl: string | null,
): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/skills/${encodeURIComponent(name)}`, {
    method: 'PUT',
    body: JSON.stringify({
      icon_url: iconUrl,
      source_url: sourceUrl,
      icon_proxy_url: iconProxyUrl,
      update_proxy_url: updateProxyUrl,
    }),
  });
}

export function deleteSkill(name: string): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/skills/${encodeURIComponent(name)}`, {
    method: 'DELETE',
  });
}

export function cleanupSkillOrphans(): Promise<SkillSettings> {
  return request<SkillSettings>('/api/skills/cleanup-orphans', { method: 'POST' });
}

export function readAgentSkillsConfig(agentId: string): Promise<SkillSettings> {
  return request<SkillSettings>(`/api/agents/${encodeURIComponent(agentId)}/skills-config`);
}

export const AGENT_SKILLS_CONFIG_CHANGED_EVENT = 'weiagent:agent-skills-config-changed';

export async function updateAgentSkillsConfig(agentId: string, overrides: SkillOverrides): Promise<SkillSettings> {
  const settings = await request<SkillSettings>(`/api/agents/${encodeURIComponent(agentId)}/skills-config`, {
    method: 'PUT',
    body: JSON.stringify(overrides),
  });
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(AGENT_SKILLS_CONFIG_CHANGED_EVENT, {
      detail: { agentId },
    }));
  }
  return settings;
}
