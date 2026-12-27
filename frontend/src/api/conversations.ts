import type {
  ChatGroup,
  GroupDispatch,
  AgentRun,
  Conversation,
  ConversationUsage,
  ConversationMessagePage,
  CreateConversationPayload,
  ImageAttachment,
  ThinkingLevel,
  UpdateConversationPayload,
  ChatShortcutAction,
  ContextCompactionEvent,
} from '../types';
import type { TaskPlan } from '../toolTypes';
import {
  agentRunListRuntimeSchema,
  agentRunRuntimeSchema,
  conversationMessagePageRuntimeSchema,
  nullableAgentRunRuntimeSchema,
} from '../apiSchemas';
import { request } from './client';

const CONVERSATION_TITLE_REQUEST_TIMEOUT_MS = 65000;

// Group scopes are UI selection keys, never agent IDs or agent configuration.
function conversationScopePath(scopeId: string): string {
  return scopeId.startsWith('group:')
    ? `/api/groups/${encodeURIComponent(scopeId.slice(6))}`
    : `/api/agents/${encodeURIComponent(scopeId)}`;
}

export async function readConversationRevisions(signal?: AbortSignal): Promise<Record<string, string>> {
  try {
    return await request<Record<string, string>>('/api/conversations/revisions', { signal, cache: 'no-store' });
  } catch {
    // An older server or a failed revision lookup must never suppress updates.
    return {};
  }
}

export function listConversations(agentId: string): Promise<Conversation[]> {
  return request<Conversation[]>(`${conversationScopePath(agentId)}/conversations`);
}

export function createConversation(
  agentId: string,
  payload: CreateConversationPayload,
): Promise<Conversation> {
  return request<Conversation>(`${conversationScopePath(agentId)}/conversations`, {
    method: 'POST',
    body: JSON.stringify(payload),
  });
}

export function updateConversation(
  conversationId: string,
  payload: UpdateConversationPayload,
): Promise<Conversation> {
  return request<Conversation>(`/api/conversations/${encodeURIComponent(conversationId)}`, {
    method: 'PUT',
    body: JSON.stringify(payload),
  });
}

export function deleteConversation(conversationId: string): Promise<void> {
  return request<void>(`/api/conversations/${encodeURIComponent(conversationId)}`, {
    method: 'DELETE',
  });
}

export function readTaskPlans(conversationId: string): Promise<TaskPlan[]> {
  return request<TaskPlan[]>(`/api/conversations/${encodeURIComponent(conversationId)}/task-plans`);
}

export function generateConversationTitle(
  conversationId: string,
  content: string,
  locale?: string,
): Promise<Conversation> {
  return request<Conversation>(`/api/conversations/${encodeURIComponent(conversationId)}/title`, {
    method: 'POST',
    body: JSON.stringify({ content, locale }),
  }, undefined, CONVERSATION_TITLE_REQUEST_TIMEOUT_MS);
}

export function readConversationMessages(
  conversationId: string,
  before?: string,
  limit = 80,
): Promise<ConversationMessagePage> {
  const query = new URLSearchParams({ limit: String(limit), lazy_tool_images: 'true' });
  if (before) query.set('before', before);
  return request(
    `/api/conversations/${encodeURIComponent(conversationId)}/messages/page?${query}`,
    undefined,
    conversationMessagePageRuntimeSchema,
  );
}

export function createMessageRun(
  conversationId: string,
  content: string,
  streamOutput: boolean,
  attachments: ImageAttachment[],
  thinkingLevel: ThinkingLevel,
  restartFromMessageId?: string,
  shortcutActions: ChatShortcutAction[] = [],
  planMode = false,
  signal?: AbortSignal,
  mentionAgentIds?: string[],
  goalMode?: boolean,
): Promise<AgentRun> {
  return request(`/api/conversations/${encodeURIComponent(conversationId)}/runs`, {
    method: 'POST',
    body: JSON.stringify({
      content,
      attachments,
      thinking_level: thinkingLevel,
      stream: streamOutput,
      shortcut_actions: shortcutActions,
      plan_mode: planMode,
      ...(mentionAgentIds?.length ? { mention_agent_ids: mentionAgentIds } : {}),
      ...(restartFromMessageId ? { restart_from_message_id: restartFromMessageId } : {}),
      ...(goalMode !== undefined ? { goal_mode: goalMode } : {}),
    }),
    signal,
  }, agentRunRuntimeSchema);
}

export function compressConversationContext(
  conversationId: string,
): Promise<ContextCompactionEvent> {
  return request<ContextCompactionEvent>(
    `/api/conversations/${encodeURIComponent(conversationId)}/context-compress`,
    { method: 'POST' },
  );
}

export function steerMessageRun(
  runId: string,
  content: string,
  attachments: ImageAttachment[] = [],
): Promise<void> {
  return request(`/api/runs/${encodeURIComponent(runId)}/steer`, {
    method: 'POST',
    body: JSON.stringify({ content, attachments }),
  });
}

export function readConversationUsage(conversationId: string): Promise<ConversationUsage> {
  return request<ConversationUsage>(`/api/conversations/${encodeURIComponent(conversationId)}/usage`);
}

export function readActiveConversationRun(conversationId: string): Promise<AgentRun | null> {
  return request(
    `/api/conversations/${encodeURIComponent(conversationId)}/run`,
    undefined,
    nullableAgentRunRuntimeSchema,
  );
}

export function listActiveAgentRuns(agentId: string): Promise<AgentRun[]> {
  return request(`${conversationScopePath(agentId)}/runs`, undefined, agentRunListRuntimeSchema);
}

export function cancelMessageRun(runId: string): Promise<AgentRun> {
  return request(`/api/runs/${encodeURIComponent(runId)}`, { method: 'DELETE' }, agentRunRuntimeSchema);
}

export function listGroups(): Promise<ChatGroup[]> {
  return request('/api/groups');
}

export function saveGroup(payload: Pick<ChatGroup, 'name' | 'coordinator_agent_id' | 'member_ids'>, id?: string): Promise<ChatGroup> {
  return request(id ? `/api/groups/${encodeURIComponent(id)}` : '/api/groups', {
    method: id ? 'PUT' : 'POST', body: JSON.stringify(payload),
  });
}

export function deleteGroup(id: string): Promise<void> {
  return request(`/api/groups/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export function readGroupSync(conversationId: string) {
  return request<Pick<Conversation, 'updated_at' | 'message_count'> & {
    revision: string;
    run: AgentRun | null;
  }>(`/api/conversations/${encodeURIComponent(conversationId)}/group-sync`, { cache: 'no-store' });
}

export function readGroupTasks(conversationId: string): Promise<GroupDispatch[]> {
  return request(`/api/conversations/${encodeURIComponent(conversationId)}/group-tasks`);
}

export function cancelGroupTask(conversationId: string, dispatchId: string): Promise<void> {
  return request(`/api/conversations/${encodeURIComponent(conversationId)}/group-tasks/${encodeURIComponent(dispatchId)}`, { method: 'DELETE' });
}

export function stopGroupConversation(conversationId: string): Promise<void> {
  return request(`/api/conversations/${encodeURIComponent(conversationId)}/group-stop`, { method: 'POST' });
}

export function retryGroupCoordinator(conversationId: string, dispatchId: string): Promise<void> {
  return request(`/api/conversations/${encodeURIComponent(conversationId)}/group-tasks/${encodeURIComponent(dispatchId)}/retry-coordinator`, { method: 'POST' });
}
