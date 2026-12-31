import type {
  AssistantBlock,
  ChatMessage,
  ContextCompactionEvent,
  ConversationUsage,
  ToolArguments,
  ToolCallState,
  ToolCallStatus,
  UiMessage,
  UiMessageItem,
} from '../types';
import { isRecord } from '../utils/isRecord';
import { readToolStartTime } from './conversationStorage';

export function genClientId(): string {
  if (typeof crypto !== 'undefined' && crypto.randomUUID) {
    return crypto.randomUUID();
  }
  return 'c' + Math.random().toString(36).slice(2, 10);
}

export function isAbortError(cause: unknown): boolean {
  return cause instanceof DOMException && cause.name === 'AbortError';
}

/**
 * The compacted context estimate is the newest snapshot of what the model can
 * see. Keeping the pre-compaction usage here makes the composer ring disagree
 * with the compaction separator until another model turn completes.
 */
export function applyContextCompactionUsage(
  usage: ConversationUsage,
  event: ContextCompactionEvent,
): ConversationUsage {
  return { ...usage, total_tokens: event.after_tokens, estimated: true };
}

export function toUiMessage(msg: ChatMessage & { role: 'user' | 'assistant' }): UiMessage {
  return { ...msg, clientId: msg.id ?? genClientId() };
}

export function parseJsonObject(value: string): ToolArguments {
  try {
    const parsed = JSON.parse(value);
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

function statusFromToolResult(result: unknown, content?: string): ToolCallStatus {
  const status = isRecord(result) ? result.status : undefined;
  if (
    status === 'completed'
    || status === 'running'
    || status === 'blocked'
    || status === 'rejected'
    || status === 'interrupted'
    || status === 'error'
    || status === 'pending_approval'
  ) {
    return status;
  }
  return content?.trimStart().startsWith('图片读取失败：') ? 'error' : 'completed';
}

export function isAssistantMessage(item: UiMessageItem): item is UiMessage & { role: 'assistant' } {
  return item.role === 'assistant';
}

export function isUserMessage(item: UiMessageItem): item is UiMessage & { role: 'user' } {
  return item.role === 'user';
}

export function listTools(message: UiMessage): ToolCallState[] {
  return (message.blocks ?? [])
    .filter((block): block is Extract<AssistantBlock, { type: 'tool' }> => block.type === 'tool')
    .map((block) => block.tool);
}

/**
 * Return the newest Plan Mode interaction that still needs an answer.
 *
 * A tool result can be restored long after it streamed (reload, switching
 * conversations, app restart), so "pending" must come from the message order
 * rather than tab-scoped UI state: the interaction is pending until a user
 * message follows it.
 */
export function findPendingPlanInteraction(
  messages: UiMessageItem[],
): Record<string, unknown> | null {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index];
    if (message.role === 'user') return null;
    if (message.role !== 'assistant' || !message.blocks?.length) continue;
    const tool = listTools(message).find(
      (item) => item.name === 'plan_mode_interaction' && isRecord(item.result?.structured_content),
    );
    if (!tool) continue;
    return tool.result?.structured_content as Record<string, unknown>;
  }
  return null;
}

const NO_PLAN_ANSWERS: Record<string, string> = Object.freeze({});

/** Map each Plan Mode interaction call to the user message that answered it. */
export function collectPlanModeAnswers(messages: UiMessageItem[]): Record<string, string> {
  let answers: Record<string, string> | undefined;
  let activeCallId = '';
  for (const message of messages) {
    if (message.role === 'assistant') {
      const block = message.blocks?.find((item) => item.type === 'tool' && item.tool.name === 'plan_mode_interaction');
      if (block?.type === 'tool' && block.tool.call_id) activeCallId = block.tool.call_id;
      continue;
    }
    if (message.role === 'user' && activeCallId) {
      answers ??= {};
      answers[activeCallId] = message.content;
      activeCallId = '';
    }
  }
  return answers ?? NO_PLAN_ANSWERS;
}

function materializeAssistantBlocks(message: UiMessage): AssistantBlock[] {
  const blocks = [...(message.blocks ?? [])];

  // Older messages only have aggregate content fields. Rebuild their first
  // visible blocks before appending new streamed segments.
  if (message.reasoning_content && !blocks.some((block) => block.type === 'reasoning')) {
    let latestTextIndex = -1;
    for (let index = blocks.length - 1; index >= 0; index -= 1) {
      if (blocks[index].type === 'text') {
        latestTextIndex = index;
        break;
      }
    }
    if (latestTextIndex >= 0) {
      blocks.splice(latestTextIndex, 0, { type: 'reasoning', content: message.reasoning_content });
    } else {
      blocks.push({ type: 'reasoning', content: message.reasoning_content });
    }
  }
  if (message.content && !blocks.some((block) => block.type === 'text')) {
    const firstToolIndex = blocks.findIndex((block) => block.type === 'tool');
    if (firstToolIndex >= 0) {
      blocks.splice(firstToolIndex, 0, { type: 'text', content: message.content });
    } else {
      blocks.push({ type: 'text', content: message.content });
    }
  }
  return blocks;
}

function setReasoningContentOnAssistant(
  message: UiMessage,
  reasoningContent: string,
): UiMessage & { role: 'assistant' } {
  const blocks: AssistantBlock[] = materializeAssistantBlocks(message)
    .filter((block) => block.type !== 'reasoning');
  blocks.push({ type: 'reasoning', content: reasoningContent });
  return {
    ...message,
    role: 'assistant',
    reasoning_content: reasoningContent,
    blocks,
  };
}

function mergeReasoningContent(existing: string | undefined, incoming: string): string {
  if (!existing) return incoming;
  if (!incoming || existing === incoming || existing.endsWith(incoming)) return existing;
  return `${existing}\n\n${incoming}`;
}

export function appendReasoningDeltaToAssistant(
  message: UiMessage,
  delta: string,
): UiMessage & { role: 'assistant' } {
  const next = setReasoningContentOnAssistant(
    message,
    (message.reasoning_content ?? '') + delta,
  );
  return { ...next, status: 'streaming' };
}

function updateAssistantTools(
  message: UiMessage,
  mapper: (tool: ToolCallState) => ToolCallState,
): UiMessage & { role: 'assistant' } {
  if (!message.blocks?.length) return { ...message, role: 'assistant' };
  let changed = false;
  const blocks = message.blocks.map((block) => {
    if (block.type !== 'tool') return block;
    const nextTool = mapper(block.tool);
    if (nextTool === block.tool) return block;
    changed = true;
    return { type: 'tool' as const, tool: nextTool };
  });
  return changed
    ? { ...message, role: 'assistant', blocks }
    : { ...message, role: 'assistant' };
}

export function upsertToolOnAssistant(
  message: UiMessage,
  tool: ToolCallState,
): UiMessage & { role: 'assistant' } {
  const blocks = materializeAssistantBlocks(message);
  const existingIndex = blocks.findIndex(
    (block) => block.type === 'tool' && block.tool.call_id === tool.call_id,
  );
  if (existingIndex >= 0) {
    const existing = blocks[existingIndex];
    if (existing.type === 'tool') {
      blocks[existingIndex] = {
        type: 'tool',
        tool: {
          ...existing.tool,
          ...tool,
          arguments: { ...existing.tool.arguments, ...tool.arguments },
          arguments_text: tool.arguments_text ?? existing.tool.arguments_text,
          result: tool.result ?? existing.tool.result,
        },
      };
    }
  } else {
    blocks.push({ type: 'tool', tool });
  }
  return { ...message, role: 'assistant', blocks };
}

export function upsertToolOnMessages(
  items: UiMessageItem[],
  tool: ToolCallState,
  agentId: string,
  conversationId: string,
): UiMessageItem[] {
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    if (isUserMessage(item)) break;
    if (isAssistantMessage(item) && !item.system_event) {
      return items.map((entry, entryIndex) => (
        entryIndex === index ? upsertToolOnAssistant(entry, tool) : entry
      ));
    }
  }
  const seed: UiMessage = {
    id: '',
    agent_id: agentId,
    conversation_id: conversationId,
    role: 'assistant',
    content: '',
    status: 'streaming',
    created_at: new Date().toISOString(),
    clientId: genClientId(),
    blocks: [{ type: 'tool', tool }],
  };
  return [...items, seed];
}

export function patchToolOnMessages(
  items: UiMessageItem[],
  callId: string,
  patch: Partial<ToolCallState> | ((tool: ToolCallState) => ToolCallState),
): UiMessageItem[] {
  return items.map((item) => {
    if (!isAssistantMessage(item) || !item.blocks?.length) return item;
    let changed = false;
    const blocks = item.blocks.map((block) => {
      if (block.type !== 'tool' || block.tool.call_id !== callId) return block;
      changed = true;
          const nextTool = typeof patch === 'function'
        ? patch(block.tool)
        : {
          ...block.tool,
          ...patch,
            arguments: patch.arguments
              ? { ...block.tool.arguments, ...patch.arguments }
              : block.tool.arguments,
            arguments_text: patch.arguments_text ?? block.tool.arguments_text,
            result: patch.result ?? block.tool.result,
        };
      return { type: 'tool' as const, tool: nextTool };
    });
    return changed ? { ...item, blocks } : item;
  });
}

export function appendTextDeltaToAssistant(message: UiMessage, delta: string): UiMessage & { role: 'assistant' } {
  const content = (message.content ?? '') + delta;
  const blocks = materializeAssistantBlocks(message);
  const last = blocks[blocks.length - 1];
  if (last && last.type === 'text') {
    blocks[blocks.length - 1] = { type: 'text', content: last.content + delta };
  } else {
    blocks.push({ type: 'text', content: delta });
  }
  return {
    ...message,
    role: 'assistant',
    content,
    blocks: blocks.length ? blocks : message.blocks,
    status: 'streaming',
  };
}

export function assistantHasVisibleBody(message: UiMessage): boolean {
  if (message.content?.trim()) return true;
  if (message.reasoning_content?.trim()) return true;
  if (message.attachments?.length) return true;
  if (listTools(message).length > 0) return true;
  return false;
}

/**
 * Locate the assistant bubble that owns the model turn currently streaming.
 *
 * Guidance (steer) messages are inserted optimistically before the backend has
 * echoed them, so they have no server id yet and trail the assistant bubble.
 * They must not split the turn or make the next assistant snapshot open a
 * duplicate bubble when the turn finishes.
 */
export function findOpenAssistantTurnIndex(items: UiMessageItem[]): number {
  let index = items.length - 1;
  while (index >= 0) {
    const item = items[index];
    if (isUserMessage(item) && !item.id) {
      index -= 1;
      continue;
    }
    break;
  }
  if (index < 0) return -1;
  const candidate = items[index];
  return isAssistantMessage(candidate) && !candidate.system_event ? index : -1;
}

/**
 * An assistant event completes one model turn, not necessarily the whole run.
 * Keep the bubble streaming until the run manager emits the terminal `done` event.
 */
export function mergeAssistantEvent(items: UiMessageItem[], msg: UiMessage): UiMessageItem[] {
  const existing = msg.id ? items.findIndex((item) => item.id === msg.id) : -1;
  if (existing >= 0) return items.map((item, index) => index === existing ? { ...item, ...msg, clientId: item.clientId } : item);
  const last = items[items.length - 1];
  // A compaction marker is rendered as its own separator. The assistant
  // response that follows it starts a new visible bubble, even though both
  // records use the assistant role in storage.
  if (last && isAssistantMessage(last) && last.system_event) {
    const blocks: AssistantBlock[] = [];
    if (msg.reasoning_content) blocks.push({ type: 'reasoning', content: msg.reasoning_content });
    if (msg.content) blocks.push({ type: 'text', content: msg.content });
    return [...items, {
      ...msg,
      blocks: blocks.length ? blocks : undefined,
      status: 'streaming' as const,
    }];
  }
  const openTurnIndex = findOpenAssistantTurnIndex(items);
  const candidate = openTurnIndex >= 0 ? items[openTurnIndex] : undefined;
  const openTurn = candidate && (!candidate.id || candidate.agent_id === msg.agent_id) ? candidate : undefined;

  if (msg.status === 'failed') {
    if (openTurn && isAssistantMessage(openTurn)) {
      return items.map((item, index) => (
        index === openTurnIndex
          ? {
            ...openTurn,
            id: msg.id || openTurn.id,
            content: msg.content || openTurn.content,
            reasoning_content: msg.reasoning_content || openTurn.reasoning_content,
            usage: msg.usage ?? openTurn.usage,
            status: 'failed' as const,
          }
          : item
      ));
    }
    return [...items, { ...msg, status: 'failed' as const }];
  }

  if (openTurn && isAssistantMessage(openTurn)) {
    const blocks = materializeAssistantBlocks(openTurn);
    return items.map((item, index) => (
      index === openTurnIndex
        ? {
          ...openTurn,
          agent_id: msg.agent_id,
          id: msg.id || openTurn.id,
          content: msg.content || openTurn.content,
          reasoning_content: msg.reasoning_content
            ? mergeReasoningContent(openTurn.reasoning_content, msg.reasoning_content)
            : openTurn.reasoning_content,
          attachments: msg.attachments?.length ? msg.attachments : openTurn.attachments,
          usage: msg.usage ?? openTurn.usage,
          blocks: blocks.length ? blocks : undefined,
          status: 'streaming' as const,
        }
        : item
    ));
  }
  const blocks: AssistantBlock[] = [];
  if (msg.reasoning_content) blocks.push({ type: 'reasoning', content: msg.reasoning_content });
  if (msg.content) blocks.push({ type: 'text', content: msg.content });
  return [...items, {
    ...msg,
    blocks: blocks.length ? blocks : undefined,
    status: 'streaming' as const,
  }];
}

export function interruptActiveRun(
  items: UiMessageItem[],
  reason: string,
  toolStatus: 'rejected' | 'error',
): UiMessageItem[] {
  let activeRunStart = -1;
  for (let index = items.length - 1; index >= 0; index -= 1) {
    const item = items[index];
    // Guidance still waiting for the server echo must not hide the assistant
    // turn that was actually interrupted.
    if (isUserMessage(item) && !item.id) continue;
    if (isUserMessage(item)) {
      activeRunStart = index;
      break;
    }
  }

  const next = items.map((item, index) => {
    if (index <= activeRunStart || !isAssistantMessage(item)) return item;
    return updateAssistantTools(item, (tool) => {
      if (tool.status !== 'running' && tool.status !== 'pending_approval') return tool;
      return {
        ...tool,
        status: tool.status === 'pending_approval' ? 'rejected' as const : toolStatus,
        result: toolStatus === 'error'
          ? { ...tool.result, message: reason }
          : { ...tool.result, reason },
      };
    });
  });

  let assistantIndex = -1;
  for (let index = next.length - 1; index > activeRunStart; index -= 1) {
    const item = next[index];
    if (isAssistantMessage(item) && item.status === 'streaming') {
      assistantIndex = index;
      break;
    }
  }
  if (assistantIndex < 0) return next;
  const assistant = next[assistantIndex];
  if (!isAssistantMessage(assistant)) return next;
  if (!assistantHasVisibleBody(assistant)) {
    return next.filter((_, index) => index !== assistantIndex);
  }
  return next.map((item, index) => (
    index === assistantIndex && isAssistantMessage(item) ? { ...item, status: 'failed' as const } : item
  ));
}

export function toUiMessageItems(raw: ChatMessage[]): UiMessageItem[] {
  const items: UiMessageItem[] = [];
  const toolOwner = new Map<string, number>();
  let lastAssistantIndex = -1;

  for (const msg of raw) {
    if (msg.system_event) {
      // Keep the persisted compaction marker separate from the next assistant
      // turn. Both records have role=assistant, but the marker is not a chat
      // response and must remain a visible timeline boundary.
      items.push(toUiMessage({ ...msg, role: 'assistant' }));
      lastAssistantIndex = -1;
      continue;
    }
    if (msg.role === 'assistant') {
      const toolCalls = Array.isArray(msg.tool_calls) ? msg.tool_calls : [];
      const tools: ToolCallState[] = toolCalls.map((call) => ({
        call_id: call.id,
        name: call.function.name,
        arguments: parseJsonObject(call.function.arguments),
        started_at_ms: call.started_at_ms ?? readToolStartTime(call.id),
        permission_mode: call.permission_mode,
        status: 'running' as const,
      }));

      // One bubble per user turn: fold all assistant/tool steps into the latest assistant.
      if (lastAssistantIndex >= 0 && isAssistantMessage(items[lastAssistantIndex]) && items[lastAssistantIndex].agent_id === msg.agent_id) {
        let merged = items[lastAssistantIndex];
        if (msg.reasoning_content?.trim()) {
          const reasoningContent = mergeReasoningContent(
            merged.reasoning_content,
            msg.reasoning_content,
          );
          merged = {
            ...setReasoningContentOnAssistant(merged, reasoningContent),
          };
        }
        if (msg.content.trim()) {
          const blocks = materializeAssistantBlocks(merged);
          blocks.push({ type: 'text', content: msg.content });
          merged = {
            ...merged,
            role: 'assistant',
            content: merged.content
              ? `${merged.content}\n\n${msg.content}`
              : msg.content,
            blocks: blocks.length ? blocks : undefined,
            usage: msg.usage ?? merged.usage,
            status: msg.status ?? merged.status,
            id: msg.id || merged.id,
          };
        }
        for (const tool of tools) {
          merged = upsertToolOnAssistant(merged, tool);
          toolOwner.set(tool.call_id, lastAssistantIndex);
        }
        if (msg.usage) merged = { ...merged, role: 'assistant', usage: msg.usage };
        items[lastAssistantIndex] = { ...merged, role: 'assistant' };
        continue;
      }

      const blocks: AssistantBlock[] = [];
      if (msg.reasoning_content?.trim()) {
        blocks.push({ type: 'reasoning', content: msg.reasoning_content });
      }
      if (msg.content.trim()) {
        blocks.push({ type: 'text', content: msg.content });
      }
      for (const tool of tools) {
        blocks.push({ type: 'tool', tool });
      }

      const ui = toUiMessage({
        ...msg,
        role: 'assistant',
        tool_calls: undefined,
      });
      ui.blocks = blocks.length ? blocks : undefined;
      items.push(ui);
      lastAssistantIndex = items.length - 1;
      for (const tool of tools) {
        toolOwner.set(tool.call_id, lastAssistantIndex);
      }
      continue;
    }

    if (msg.role === 'tool') {
      const result = parseJsonObject(msg.content);
      if (msg.attachments?.length) result.attachments = msg.attachments;
      const callId = msg.tool_call_id ?? msg.id;
      const ownerIndex = toolOwner.get(callId);
      const status = statusFromToolResult(result, msg.content);
      if (ownerIndex !== undefined) {
        const current = items[ownerIndex];
        if (isAssistantMessage(current)) {
          const existing = listTools(current).find((tool) => tool.call_id === callId);
          items[ownerIndex] = upsertToolOnAssistant(current, {
            call_id: callId,
            name: existing?.name ?? 'tool',
            arguments: existing?.arguments ?? {},
            permission_mode: existing?.permission_mode,
            status,
            result,
          });
        }
      } else if (lastAssistantIndex >= 0 && isAssistantMessage(items[lastAssistantIndex]) && items[lastAssistantIndex].agent_id === msg.agent_id) {
        items[lastAssistantIndex] = upsertToolOnAssistant(items[lastAssistantIndex], {
          call_id: callId,
          name: 'tool',
          arguments: {},
          status,
          result,
        });
        toolOwner.set(callId, lastAssistantIndex);
      } else {
        const orphan: UiMessage = {
          id: msg.id,
          agent_id: msg.agent_id,
          conversation_id: msg.conversation_id,
          role: 'assistant',
          content: '',
          status: 'done',
          created_at: msg.created_at,
          clientId: msg.id ?? genClientId(),
          blocks: [{
            type: 'tool',
            tool: {
              call_id: callId,
              name: 'tool',
              arguments: {},
              status,
              result,
            },
          }],
        };
        items.push(orphan);
        lastAssistantIndex = items.length - 1;
        toolOwner.set(callId, lastAssistantIndex);
      }
      continue;
    }

    if (msg.role === 'user') {
      items.push(toUiMessage(msg as ChatMessage & { role: 'user' }));
      lastAssistantIndex = -1;
    }
  }

  return items;
}

/**
 * Merge a history snapshot with messages that arrived while that snapshot was
 * loading (an optimistic send or the live run stream). History is the base;
 * live messages are kept when they are not already represented in history.
 */
export function mergeLoadedAndLiveMessages(
  loaded: UiMessageItem[],
  live: UiMessageItem[],
  loadedStartedAtMs: number,
): UiMessageItem[] {
  if (live.length === 0) return loaded;
  const result = [...loaded];
  const idIndexes = new Map<string, number>();
  result.forEach((item, index) => {
    if (item.id) idIndexes.set(item.id, index);
  });
  for (const item of live) {
    if (item.id && idIndexes.has(item.id)) {
      const index = idIndexes.get(item.id)!;
      // Prefer the live copy because it can contain streamed updates that the
      // history snapshot (taken before those updates) does not have yet.
      result[index] = item;
      continue;
    }
    if (!item.id && isUserMessage(item)) {
      const loadedUser = result.some((loadedItem) => (
        Boolean(loadedItem.id)
        && isUserMessage(loadedItem)
        && loadedItem.conversation_id === item.conversation_id
        && loadedItem.agent_id === item.agent_id
        && loadedItem.content === item.content
        && (loadedItem.attachments?.length ?? 0) === (item.attachments?.length ?? 0)
        && Date.parse(loadedItem.created_at) >= loadedStartedAtMs - 1000
      ));
      if (loadedUser) continue;
    }
    result.push(item);
    if (item.id) idIndexes.set(item.id, result.length - 1);
  }
  return result;
}
