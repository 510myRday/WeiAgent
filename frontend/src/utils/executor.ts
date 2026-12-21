const GROUP_EXECUTOR_PREFIX = 'group:';

type TaskExecutor = { kind: 'agent' | 'group'; id: string };

export function executorValue(agentId?: string | null, groupId?: string | null): string {
  return groupId ? `${GROUP_EXECUTOR_PREFIX}${groupId}` : agentId ?? '';
}

/** Legacy drafts stored bare agent ids; prefixed values carry the executor kind. */
export function parseTaskExecutor(value: string): TaskExecutor | null {
  if (!value) return null;
  if (value.startsWith(GROUP_EXECUTOR_PREFIX)) {
    const id = value.slice(GROUP_EXECUTOR_PREFIX.length);
    return id ? { kind: 'group', id } : null;
  }
  return { kind: 'agent', id: value };
}
