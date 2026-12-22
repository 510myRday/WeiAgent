import type { UiMessageItem } from '../../types';

/** Changes when a task-planning tool call reaches a new execution result. */
export function getTaskPlanSyncKey(messages: UiMessageItem[]): string {
  const keys: string[] = [];
  for (const message of messages) {
    if (!message.blocks) continue;
    for (const block of message.blocks) {
      if (block.type !== 'tool' || block.tool.name !== 'task_planning') continue;
      const { call_id, status, result } = block.tool;
      keys.push(`${call_id}:${status}:${JSON.stringify(result ?? null)}`);
    }
  }
  return keys.join('|');
}

/** The task plan panel only exists for agents that enabled the tool. */
export function shouldShowTaskPlanPanel({
  hasActiveConversation,
  taskPlanningEnabled,
  planMode,
}: {
  hasActiveConversation: boolean;
  taskPlanningEnabled: boolean;
  planMode: boolean;
}): boolean {
  return hasActiveConversation
    && taskPlanningEnabled
    && !planMode;
}
