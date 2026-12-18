import { useState, useCallback, useEffect, useRef } from 'react';
import { mapConcurrent } from '../utils/async';
import { writeComposerDraft } from '../features/chat/composerDrafts';
import { writeChatDraft } from '../features/chat/chatDrafts';
import { useI18n } from '../i18n';
import type {
  AgentRun,
  AgentRunPhase,
  Conversation,
  ConversationUsage,
  ChatShortcutAction,
  ContextCompactionEvent,
  ImageAttachment,
  ModelUsage,
  ThinkingLevel,
  StreamEvent,
  ToolCallState,
  UiMessage,
  UiMessageItem,
} from '../types';
import {
  listConversations,
  listActiveAgentRuns,
  createConversation,
  generateConversationTitle,
  createMessageRun,
  steerMessageRun,
  cancelMessageRun,
  deleteConversation,
  readConversationMessages,
  readActiveConversationRun,
  readConversationUsage,
  streamRunEvents,
  updateConversation,
} from '../api';
import {
  applyContextCompactionUsage,
  appendTextDeltaToAssistant,
  appendReasoningDeltaToAssistant,
  assistantHasVisibleBody,
  findOpenAssistantTurnIndex,
  genClientId,
  interruptActiveRun,
  isAbortError,
  isAssistantMessage,
  isUserMessage,
  mergeAssistantEvent,
  parseJsonObject,
  patchToolOnMessages,
  toUiMessage,
  toUiMessageItems,
  listTools,
  mergeLoadedAndLiveMessages,
  upsertToolOnMessages,
} from './conversationMessages';
import { parsePlanModeInteractionText, type PlanModeEvent } from '../features/chat/planModeProtocol';
import {
  CONVERSATION_SNAPSHOTS_STORAGE_KEY,
  CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY,
  UNREAD_CONVERSATIONS_STORAGE_KEY,
  clearToolStartTime,
  isEmptyConversation,
  normalizeUnreadConversationMap,
  readJsonStorage,
  readToolStartTime,
  sortConversationList,
  sweepStaleToolStartTimes,
  unreadMapsEqual,
  writeJsonStorage,
  writeToolStartTime,
  type ConversationSnapshotMap,
  type ConversationRunSnapshotMap,
  type UnreadConversationMap,
} from './conversationStorage';
import { readPersistedConversationId, writePersistedConversationId } from '../utils/navigationState';

const EMPTY_USAGE: ConversationUsage = {
  input_tokens: 0,
  output_tokens: 0,
  cache_write_tokens: 0,
  cache_read_tokens: 0,
  total_tokens: 0,
  cost_usd: 0,
};

export type PendingChatMessage = {
  id: string;
  content: string;
  attachments: ImageAttachment[];
  agentId: string;
  conversationId: string;
  isStreamMode: boolean;
  thinkingLevel: ThinkingLevel;
  shortcutActions: ChatShortcutAction[];
  planMode: boolean;
  mentionAgentIds?: string[];
  goalMode?: boolean;
};

export type PendingMessageMoveDirection = 'up' | 'down';

function modelUsageToConversationUsage(usage: ModelUsage): ConversationUsage {
  const promptTokens = usage.total_prompt_tokens && usage.total_prompt_tokens > 0
    ? usage.total_prompt_tokens
    : usage.input_tokens + usage.cache_read_tokens + usage.cache_write_tokens;

  return {
    input_tokens: usage.input_tokens,
    output_tokens: usage.output_tokens,
    cache_write_tokens: usage.cache_write_tokens,
    cache_read_tokens: usage.cache_read_tokens,
    total_prompt_tokens: usage.total_prompt_tokens,
    uncached_input_tokens: usage.uncached_input_tokens,
    cache_hit_ratio: usage.cache_hit_ratio,
    total_tokens: promptTokens + usage.output_tokens,
    cost_usd: usage.cost_usd,
    image_count: usage.image_count,
  };
}

type UseConversationsOptions = {
  activeAgentId: string;
  newConversationTitle: string;
  imageOnlyConversationTitle: string;
  imageAttachmentTitleNote: string;
  runCancelledMessage: string;
  runInterruptedMessage: string;
  onError?: (msg: string) => void;
};

export function useConversations({
  activeAgentId,
  newConversationTitle,
  imageOnlyConversationTitle,
  imageAttachmentTitleNote,
  runCancelledMessage,
  runInterruptedMessage,
  onError,
}: UseConversationsOptions) {
  const { locale, t } = useI18n();
  const [conversations, setConversations] = useState<Conversation[]>([]);
  const [conversationsScopeId, setConversationsScopeId] = useState('');
  const [activeConversationId, setActiveConversationId] = useState('');
  const [messages, setMessages] = useState<UiMessageItem[]>([]);
  const [hasOlderMessages, setHasOlderMessages] = useState(false);
  const [isLoadingOlderMessages, setIsLoadingOlderMessages] = useState(false);
  const [isLoadingConversations, setIsLoadingConversations] = useState(false);
  const [conversationsError, setConversationsError] = useState('');
  const [isLoadingChat, setIsLoadingChat] = useState(false);
  const [isSending, setIsSending] = useState(false);
  const [runPhase, setRunPhase] = useState<AgentRunPhase>('idle');
  const [retryStatus, setRetryStatus] = useState<{ attempt: number; maxAttempts: number; reason: string } | null>(null);
  const [planModeInteraction, setPlanModeInteraction] = useState<Record<string, unknown> | null>(null);
  const [planModePending, setPlanModePending] = useState(false);
  const [planModeStreamingInteraction, setPlanModeStreamingInteraction] = useState<PlanModeEvent | null>(null);
  const [pendingMessages, setPendingMessages] = useState<PendingChatMessage[]>([]);
  const [conversationUsage, setConversationUsage] = useState<ConversationUsage>(EMPTY_USAGE);
  const [runningConversationIds, setRunningConversationIds] = useState<Set<string>>(() => new Set());
  const [unreadConversationIdsByAgent, setUnreadConversationIdsByAgent] = useState<UnreadConversationMap>(
    () => normalizeUnreadConversationMap(readJsonStorage(UNREAD_CONVERSATIONS_STORAGE_KEY, {})),
  );

  const loadChatIdRef = useRef(0);
  const olderMessagesRequestIdRef = useRef(0);
  const olderMessagesCursorRef = useRef('');
  const conversationsRequestIdRef = useRef(0);
  const runningRequestIdRef = useRef(0);
  const resumeRequestIdRef = useRef(0);
  const sendRequestIdRef = useRef(0);
  const sendAbortControllerRef = useRef<AbortController | null>(null);
  const foregroundRequestRef = useRef<{ requestId: number; conversationId: string; agentId: string } | null>(null);
  const pendingCreateRunsRef = useRef(new Map<number, {
    conversationId: string;
    agentId: string;
    cancelled: boolean;
  }>());
  const mountedRef = useRef(true);
  const unreadRefreshRequestIdRef = useRef(0);
  const activeRunIdRef = useRef('');
  const activeStreamRef = useRef({ agentId: '', conversationId: '', responderId: '' });
  const suppressNextLoadConversationIdRef = useRef('');
  const pendingDeltaRef = useRef('');
  const deltaTimerRef = useRef<number | undefined>(undefined);
  const onErrorRef = useRef(onError);
  const tRef = useRef(t);
  const activeAgentIdRef = useRef(activeAgentId);
  const activeConversationIdRef = useRef(activeConversationId);
  const planModeCallIdsRef = useRef<Set<string>>(new Set());
  const planModeArgumentsRef = useRef('');
  const unreadConversationIdsRef = useRef(unreadConversationIdsByAgent);
  const [initialSnapshots] = useState(() => ({
    conversations: readJsonStorage<ConversationSnapshotMap>(CONVERSATION_SNAPSHOTS_STORAGE_KEY, {}),
    runs: readJsonStorage<ConversationRunSnapshotMap>(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, {}),
  }));
  const conversationSnapshotsRef = useRef(initialSnapshots.conversations);
  const conversationRunSnapshotsRef = useRef(initialSnapshots.runs);
  onErrorRef.current = onError;
  tRef.current = t;
  activeAgentIdRef.current = activeAgentId;
  activeConversationIdRef.current = activeConversationId;
  useEffect(() => {
    setPlanModeInteraction(null);
  }, [activeConversationId]);
  unreadConversationIdsRef.current = unreadConversationIdsByAgent;
  // Read via ref inside callbacks (e.g. `send`) so they keep a stable identity
  // while messages update every stream flush.
  const messagesRef = useRef(messages);
  messagesRef.current = messages;
  const conversationsRef = useRef(conversations);
  conversationsRef.current = conversations;
  const pendingMessagesRef = useRef(pendingMessages);
  pendingMessagesRef.current = pendingMessages;
  const sendRef = useRef<((
    content: string,
    agentId: string,
    isStreamMode: boolean,
    attachments: ImageAttachment[],
    thinkingLevel: ThinkingLevel,
    restartFromMessageId?: string,
    shortcutActions?: ChatShortcutAction[],
    planMode?: boolean,
    mentionAgentIds?: string[],
    goalMode?: boolean,
  ) => Promise<void>)>();

  const updateUnreadConversationIds = useCallback(
    (mapper: (current: UnreadConversationMap) => UnreadConversationMap) => {
      setUnreadConversationIdsByAgent((current) => {
        const next = normalizeUnreadConversationMap(mapper(current));
        if (unreadMapsEqual(current, next)) return current;
        unreadConversationIdsRef.current = next;
        writeJsonStorage(UNREAD_CONVERSATIONS_STORAGE_KEY, next);
        return next;
      });
    },
    [],
  );

  const markConversationRead = useCallback((agentId: string, conversationId: string) => {
    if (!agentId || !conversationId) return;
    updateUnreadConversationIds((current) => ({
      ...current,
      [agentId]: (current[agentId] ?? []).filter((id) => id !== conversationId),
    }));
    delete conversationSnapshotsRef.current[conversationId];
    writeJsonStorage(CONVERSATION_SNAPSHOTS_STORAGE_KEY, conversationSnapshotsRef.current);
  }, [updateUnreadConversationIds]);

  const reconcileConversationList = useCallback((
    agentId: string,
    nextConversations: Conversation[],
    activeRunIds: Map<string, string>,
    persist = true,
  ) => {
    const nextUnread = { ...unreadConversationIdsRef.current };
    let unreadChanged = false;
    const visibleConversationId = activeAgentIdRef.current === agentId
      ? activeConversationIdRef.current
      : '';
    for (const conversation of nextConversations) {
      const previousMessageCount = conversationSnapshotsRef.current[conversation.id];
      const messageCountChanged = previousMessageCount !== undefined
        && conversation.message_count > previousMessageCount;
      const isVisible = conversation.id === visibleConversationId;
      const currentRunId = activeRunIds.get(conversation.id);
      const previousRunId = conversationRunSnapshotsRef.current[conversation.id];
      const runFinished = previousRunId !== undefined && previousRunId !== currentRunId;
      const isRunning = currentRunId !== undefined;
      const currentIds = nextUnread[agentId] ?? [];

      const shouldMarkUnread = (messageCountChanged && !isRunning) || runFinished;
      if (shouldMarkUnread && !isVisible && !currentIds.includes(conversation.id)) {
        nextUnread[agentId] = [...currentIds, conversation.id];
        unreadChanged = true;
      }
      if (isVisible && currentIds.includes(conversation.id)) {
        nextUnread[agentId] = currentIds.filter((id) => id !== conversation.id);
        unreadChanged = true;
      }

      // Keep the pre-run count while a background run is active so its final
      // message-count increase is detected on the next poll.
      if (!isRunning || isVisible || previousMessageCount === undefined) {
        conversationSnapshotsRef.current[conversation.id] = conversation.message_count;
      }
      if (currentRunId) {
        conversationRunSnapshotsRef.current[conversation.id] = currentRunId;
      } else {
        delete conversationRunSnapshotsRef.current[conversation.id];
      }
    }

    const listedConversationIds = new Set(nextConversations.map((conversation) => conversation.id));
    const existingUnreadIds = nextUnread[agentId] ?? [];
    const retainedUnreadIds = existingUnreadIds.filter((id) => listedConversationIds.has(id));
    if (retainedUnreadIds.length !== existingUnreadIds.length) {
      nextUnread[agentId] = retainedUnreadIds;
      unreadChanged = true;
    }

    if (unreadChanged) {
      const normalized = normalizeUnreadConversationMap(nextUnread);
      unreadConversationIdsRef.current = normalized;
      writeJsonStorage(UNREAD_CONVERSATIONS_STORAGE_KEY, normalized);
      setUnreadConversationIdsByAgent((current) => unreadMapsEqual(current, normalized) ? current : normalized);
    }
    if (persist) {
      writeJsonStorage(CONVERSATION_SNAPSHOTS_STORAGE_KEY, conversationSnapshotsRef.current);
      writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, conversationRunSnapshotsRef.current);
    }
  }, []);

  const refreshUnreadState = useCallback(async (agentIds: string[]) => {
    const requestId = ++unreadRefreshRequestIdRef.current;
    const uniqueAgentIds = [...new Set(agentIds.filter(Boolean))];
    const results = await mapConcurrent(uniqueAgentIds, 4, async (agentId) => {
      try {
        const [conversations, activeRuns] = await Promise.all([listConversations(agentId), listActiveAgentRuns(agentId)]);
        return { status: 'fulfilled' as const, value: { agentId, conversations, activeRuns } };
      } catch { return { status: 'rejected' as const }; }
    });
    if (requestId !== unreadRefreshRequestIdRef.current) return;
    const listedConversationIds = new Set<string>();

    for (const result of results) {
      if (result.status !== 'fulfilled') continue;
      const { agentId, conversations: next, activeRuns } = result.value;
      next.forEach((conversation) => listedConversationIds.add(conversation.id));
      reconcileConversationList(
        agentId,
        next,
        new Map(activeRuns.map((run) => [run.conversation_id, run.id])),
        false,
      );
      if (agentId !== activeAgentIdRef.current) continue;
      const sorted = sortConversationList(next);
      setConversations((current) => (
        JSON.stringify(current) === JSON.stringify(sorted) ? current : sorted
      ));
      setConversationsScopeId(agentId);
      setRunningConversationIds((current) => {
        const nextIds = new Set(activeRuns.map((run) => run.conversation_id));
        if (current.size === nextIds.size && [...nextIds].every((id) => current.has(id))) {
          return current;
        }
        return nextIds;
      });
    }
    // Failed scopes are not empty scopes. Keep their baselines until an authoritative refresh succeeds.
    if (results.every((result) => result.status === 'fulfilled')) {
      for (const conversationId of Object.keys(conversationSnapshotsRef.current)) {
        if (!listedConversationIds.has(conversationId)) delete conversationSnapshotsRef.current[conversationId];
      }
      for (const conversationId of Object.keys(conversationRunSnapshotsRef.current)) {
        if (!listedConversationIds.has(conversationId)) delete conversationRunSnapshotsRef.current[conversationId];
      }
    }
    writeJsonStorage(CONVERSATION_SNAPSHOTS_STORAGE_KEY, conversationSnapshotsRef.current);
    writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, conversationRunSnapshotsRef.current);
  }, [reconcileConversationList]);

  useEffect(() => {
    sweepStaleToolStartTimes();
  }, []);

  useEffect(() => {
    if (activeAgentId && activeConversationId) {
      markConversationRead(activeAgentId, activeConversationId);
    }
  }, [activeAgentId, activeConversationId, markConversationRead]);

  const loadConversationsForAgent = useCallback(async (agentId: string) => {
    const requestId = ++conversationsRequestIdRef.current;
    setIsLoadingConversations(true);
    setConversationsError('');
    const [conversationsResult, activeRunsResult] = await Promise.allSettled([
      listConversations(agentId),
      listActiveAgentRuns(agentId),
    ]);
    if (requestId !== conversationsRequestIdRef.current) return;

    if (conversationsResult.status === 'fulfilled') {
      const next = conversationsResult.value;
      const activeRunIds = activeRunsResult.status === 'fulfilled'
        ? new Map(activeRunsResult.value.map((run) => [run.conversation_id, run.id]))
        : new Map<string, string>();
      reconcileConversationList(agentId, next, activeRunIds);
      const sorted = sortConversationList(next);
      setConversations((current) => (
        JSON.stringify(current) === JSON.stringify(sorted) ? current : sorted
      ));
      setConversationsScopeId(agentId);
      const storedConversationId = readPersistedConversationId(agentId);
      const currentConversationId = activeConversationIdRef.current;
      const nextActiveConversationId = currentConversationId && sorted.some((conversation) => conversation.id === currentConversationId)
        ? currentConversationId
        : sorted.some((conversation) => conversation.id === storedConversationId)
          ? storedConversationId
          : sorted[0]?.id ?? '';
      setActiveConversationId(nextActiveConversationId);
      writePersistedConversationId(agentId, nextActiveConversationId);
    } else {
      const message = conversationsResult.reason instanceof Error
        ? conversationsResult.reason.message
        : tRef.current('error.loadConversationsFailed');
      setConversationsError(message);
      onErrorRef.current?.(message);
    }

    if (activeRunsResult.status === 'fulfilled') {
      setRunningConversationIds(new Set(activeRunsResult.value.map((run) => run.conversation_id)));
    } else {
      setRunningConversationIds(new Set());
      onErrorRef.current?.(
        activeRunsResult.reason instanceof Error
          ? activeRunsResult.reason.message
          : tRef.current('error.loadActiveRunsFailed'),
      );
    }
    setIsLoadingConversations(false);
  }, [reconcileConversationList]);

  const loadMessages = useCallback(async (conversationId: string, silent = false) => {
    const sendGeneration = sendRequestIdRef.current;
    const loadStartedAtMs = Date.now();
    resumeRequestIdRef.current += 1;
    olderMessagesRequestIdRef.current += 1;
    const requestId = ++loadChatIdRef.current;
    if (suppressNextLoadConversationIdRef.current === conversationId) {
      suppressNextLoadConversationIdRef.current = '';
      setIsLoadingChat(false);
      return true;
    }
    if (silent && foregroundRequestRef.current?.conversationId === conversationId) return false;
    if (!silent) {
      setIsLoadingChat(true);
      setMessages([]);
      setHasOlderMessages(false);
      olderMessagesCursorRef.current = '';
    }
    try {
      const page = await readConversationMessages(conversationId, undefined, silent ? Math.max(80, messagesRef.current.length * 4) : 80);
      if (requestId !== loadChatIdRef.current) return false;
      const sendStartedDuringLoad = sendGeneration !== sendRequestIdRef.current;
      if (sendStartedDuringLoad && silent) return false;
      const nextMessages = toUiMessageItems(page.messages);
      if (sendStartedDuringLoad) {
        // The user sent a new message while the older history was loading.
        // Keep the live optimistic/streamed messages instead of replacing them
        // with a snapshot that predates the send.
        setMessages((current) => mergeLoadedAndLiveMessages(nextMessages, current, loadStartedAtMs));
        setConversationUsage(page.usage ?? EMPTY_USAGE);
        olderMessagesCursorRef.current = page.next_cursor ?? '';
        setHasOlderMessages(page.has_more);
        // Do not let the caller resume a second stream over the active send.
        return false;
      }
      if (!silent || JSON.stringify(messagesRef.current) !== JSON.stringify(nextMessages)) {
        setMessages(nextMessages);
      }
      setConversationUsage(page.usage ?? EMPTY_USAGE);
      olderMessagesCursorRef.current = page.next_cursor ?? '';
      setHasOlderMessages(page.has_more);
      return true;
    } catch (cause) {
      if (requestId === loadChatIdRef.current) {
        onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.loadMessagesFailed'));
      }
      return false;
    } finally {
      if (requestId === loadChatIdRef.current) setIsLoadingChat(false);
    }
  }, []);

  const clearChat = useCallback(() => {
    ++loadChatIdRef.current;
    ++olderMessagesRequestIdRef.current;
    ++conversationsRequestIdRef.current;
    ++runningRequestIdRef.current;
    ++resumeRequestIdRef.current;
    setConversations([]);
    setConversationsScopeId('');
    setActiveConversationId('');
    setMessages([]);
    setConversationUsage(EMPTY_USAGE);
    setHasOlderMessages(false);
    setIsLoadingOlderMessages(false);
    olderMessagesCursorRef.current = '';
    setRunningConversationIds(new Set());
    setIsLoadingConversations(false);
    setConversationsError('');
    setIsLoadingChat(false);
    setRunPhase('idle');
    setRetryStatus(null);
  }, []);

  const refreshRunningConversations = useCallback(async (agentId: string) => {
    const requestId = ++runningRequestIdRef.current;
    try {
      const activeRuns = await listActiveAgentRuns(agentId);
      if (requestId !== runningRequestIdRef.current) return;
      const next = new Set(activeRuns.map((run) => run.conversation_id));
      setRunningConversationIds((current) => {
        if (current.size === next.size && [...next].every((id) => current.has(id))) {
          return current;
        }
        return next;
      });
    } catch {
      // The next refresh will retry while the chat view is active.
    }
  }, []);

  const loadOlderMessages = useCallback(async (conversationId: string) => {
    const cursor = olderMessagesCursorRef.current;
    if (!cursor) return false;
    const requestId = ++olderMessagesRequestIdRef.current;
    setIsLoadingOlderMessages(true);
    try {
      const page = await readConversationMessages(conversationId, cursor);
      if (requestId !== olderMessagesRequestIdRef.current) return false;
      setMessages((current) => [...toUiMessageItems(page.messages), ...current]);
      if (page.usage) setConversationUsage(page.usage);
      olderMessagesCursorRef.current = page.next_cursor ?? '';
      setHasOlderMessages(page.has_more);
      return true;
    } catch (cause) {
      if (requestId === olderMessagesRequestIdRef.current) {
        onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.loadOlderMessagesFailed'));
      }
      return false;
    } finally {
      if (requestId === olderMessagesRequestIdRef.current) setIsLoadingOlderMessages(false);
    }
  }, []);

  const applyDelta = useCallback((delta: string) => {
    setMessages((current) => {
      const last = current[current.length - 1];
      // Keep one assistant bubble for the whole model turn, including
      // post-tool text. Optimistic guidance messages may trail the bubble;
      // they must not make the turn's remaining text land in a second bubble.
      const turnIndex = findOpenAssistantTurnIndex(current);
      const turn = turnIndex >= 0 ? current[turnIndex] : undefined;
      if (turn && isAssistantMessage(turn) && (!activeStreamRef.current.agentId.startsWith('group:') || turn.status === 'streaming')) {
        return current.map((item, index) => (
          index === turnIndex
            ? appendTextDeltaToAssistant(
              { ...turn, status: turn.status === 'failed' ? turn.status : 'streaming' },
              delta,
            )
            : item
        ));
      }
      return [
        ...current,
        {
          id: '',
          agent_id: activeStreamRef.current.responderId || last?.agent_id || activeStreamRef.current.agentId,
          conversation_id: last?.conversation_id ?? activeStreamRef.current.conversationId,
          role: 'assistant' as const,
          content: delta,
          status: 'streaming' as const,
          created_at: new Date().toISOString(),
          clientId: genClientId(),
          blocks: undefined,
        },
      ];
    });
  }, []);

  const applyReasoningDelta = useCallback((delta: string) => {
    setMessages((current) => {
      const last = current[current.length - 1];
      const turnIndex = findOpenAssistantTurnIndex(current);
      const turn = turnIndex >= 0 ? current[turnIndex] : undefined;
      if (turn && isAssistantMessage(turn) && (!activeStreamRef.current.agentId.startsWith('group:') || turn.status === 'streaming')) {
        return current.map((item, index) => (
          index === turnIndex ? appendReasoningDeltaToAssistant(turn, delta) : item
        ));
      }
      return [
        ...current,
        {
          id: '',
          agent_id: activeStreamRef.current.responderId || last?.agent_id || activeStreamRef.current.agentId,
          conversation_id: last?.conversation_id ?? activeStreamRef.current.conversationId,
          role: 'assistant' as const,
          content: '',
          reasoning_content: delta,
          status: 'streaming' as const,
          created_at: new Date().toISOString(),
          clientId: genClientId(),
        },
      ];
    });
  }, []);

  const flushPendingDelta = useCallback(() => {
    if (deltaTimerRef.current !== undefined) {
      window.clearTimeout(deltaTimerRef.current);
      deltaTimerRef.current = undefined;
    }
    const delta = pendingDeltaRef.current;
    pendingDeltaRef.current = '';
    if (delta) applyDelta(delta);
  }, [applyDelta]);

  const appendDelta = useCallback((delta: string) => {
    pendingDeltaRef.current += delta;
    if (deltaTimerRef.current !== undefined) return;
    deltaTimerRef.current = window.setTimeout(() => {
      deltaTimerRef.current = undefined;
      const buffered = pendingDeltaRef.current;
      pendingDeltaRef.current = '';
      if (buffered) applyDelta(buffered);
    }, 32);
  }, [applyDelta]);

  const detachActiveRun = useCallback(() => {
    flushPendingDelta();
    resumeRequestIdRef.current += 1;
    sendRequestIdRef.current += 1;
    // Only detach from the UI stream. The create-run POST and the server run
    // itself are intentionally not aborted: switching conversations must not
    // discard a message that has not been persisted yet.
    sendAbortControllerRef.current?.abort();
    sendAbortControllerRef.current = null;
    activeRunIdRef.current = '';
    foregroundRequestRef.current = null;
    setRunPhase('idle');
    setIsSending(false);
    setRetryStatus(null);
  }, [flushPendingDelta]);

  const selectConversation = useCallback((conversationId: string) => {
    const foreground = foregroundRequestRef.current;
    if (foreground && foreground.conversationId !== conversationId) {
      // Switching views always detaches the visible stream, even when the
      // switch did not originate from the conversation list.
      detachActiveRun();
    }
    ++loadChatIdRef.current;
    ++olderMessagesRequestIdRef.current;
    ++resumeRequestIdRef.current;
    setActiveConversationId(conversationId);
    writePersistedConversationId(activeAgentId, conversationId);
    setMessages([]);
    setConversationUsage(EMPTY_USAGE);
    setHasOlderMessages(false);
    setIsLoadingOlderMessages(false);
    setRetryStatus(null);
    olderMessagesCursorRef.current = '';
    setIsLoadingChat(Boolean(conversationId));
  }, [activeAgentId, detachActiveRun]);

  const cancelActiveSend = useCallback(() => {
    flushPendingDelta();
    resumeRequestIdRef.current += 1;
    const runId = activeRunIdRef.current;
    const conversationId = activeStreamRef.current.conversationId;
    const agentId = activeStreamRef.current.agentId;
    const cancelConversationId = activeConversationIdRef.current || conversationId;
    for (const meta of pendingCreateRunsRef.current.values()) {
      if (meta.conversationId === cancelConversationId) meta.cancelled = true;
    }
    sendRequestIdRef.current += 1;
    sendAbortControllerRef.current?.abort();
    sendAbortControllerRef.current = null;
    activeRunIdRef.current = '';
    foregroundRequestRef.current = null;
    if (runId) {
      setRunningConversationIds((current) => {
        const next = new Set(current);
        next.delete(conversationId);
        return next;
      });
      void cancelMessageRun(runId)
        .then(async () => {
          try {
            setConversationUsage(await readConversationUsage(conversationId));
          } catch {
            // Usage refresh will retry when the conversation is opened again.
          }
          if (agentId) void loadConversationsForAgent(agentId);
        })
        .catch((cause) => {
          onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.cancelRunFailed'));
        });
    }
    setMessages((current) => {
      return interruptActiveRun(current, runCancelledMessage, 'rejected');
    });
    setRunPhase('idle');
    setIsSending(false);
    setRetryStatus(null);
  }, [flushPendingDelta, loadConversationsForAgent, runCancelledMessage]);

  const handleStreamEvent = useCallback(
    (evt: StreamEvent) => {
      if (evt.event !== 'delta') {
        flushPendingDelta();
      }
      if (evt.event === 'error') {
        setPlanModePending(false);
        setRetryStatus(null);
        setMessages((current) => {
          return interruptActiveRun(current, runInterruptedMessage, 'error');
        });
        onErrorRef.current?.(typeof evt.data === 'string' ? evt.data : tRef.current('error.streamFailed'));
        return;
      }
      if (evt.event === 'done') {
        setPlanModePending(false);
        setRetryStatus(null);
        setMessages((current) => {
          const turnIndex = findOpenAssistantTurnIndex(current);
          const turn = turnIndex >= 0 ? current[turnIndex] : undefined;
          if (!turn || !isAssistantMessage(turn) || turn.status !== 'streaming') {
            return current;
          }
          if (!assistantHasVisibleBody(turn)) {
            return current.filter((_, index) => index !== turnIndex);
          }
          return current.map((item, index) => (
            index === turnIndex ? { ...turn, status: 'done' as const } : item
          ));
        });
        return;
      }
      if (evt.event === 'cancelled') {
        setPlanModePending(false);
        setRetryStatus(null);
        setMessages((current) => {
          return interruptActiveRun(current, runCancelledMessage, 'rejected');
        });
        return;
      }
      if (evt.event === 'phase') {
        const phase = (evt.data as { phase: Exclude<AgentRunPhase, 'idle'> }).phase;
        setRunPhase(phase);
        // Each waiting_for_model phase starts a fresh model-request retry
        // budget. Keep the status during the wait itself, then clear it when
        // the next model turn or another run phase begins.
        setRetryStatus(null);
        return;
      }
      if (evt.event === 'retry') {
        const data = evt.data as { attempt: number; max_attempts: number; reason: string };
        setRetryStatus({
          attempt: data.attempt,
          maxAttempts: data.max_attempts,
          reason: data.reason,
        });
        return;
      }
      if (evt.event === 'user') {
        const msg = toUiMessage(evt.data as Parameters<typeof toUiMessage>[0]);
        setMessages((current) => {
          if (current.some((item) => item.id && item.id === msg.id)) return current;
          // Match the newest optimistic message so an image-only steer does not
          // replace an unrelated older user turn that also has empty text.
          let optimisticIndex = -1;
          for (let index = current.length - 1; index >= 0; index -= 1) {
            const item = current[index];
            if (isUserMessage(item) && !item.id && (item.content === msg.content || (activeStreamRef.current.agentId.startsWith('group:') && msg.content.startsWith('@') && msg.content.endsWith(` ${item.content}`)))) {
              optimisticIndex = index;
              break;
            }
          }
          if (optimisticIndex >= 0) {
            return current.map((item, index) => index === optimisticIndex ? { ...msg, clientId: item.clientId } : item);
          }
          // Resuming a group run can create a streaming placeholder before the
          // SSE replay supplies the persisted user turn. Once that user event
          // arrives, drop the still-empty tail placeholder instead of leaving
          // an orphan assistant bubble above it. The following assistant or
          // tool event creates the real bubble after the user message.
          const last = current[current.length - 1];
          const withoutEmptyPlaceholder = last
            && isAssistantMessage(last)
            && !last.id
            && last.status === 'streaming'
            && !assistantHasVisibleBody(last)
            ? current.slice(0, -1)
            : current;
          return [...withoutEmptyPlaceholder, msg];
        });
        return;
      }
      if (evt.event === 'delta') {
        setRetryStatus(null);
        appendDelta(evt.data as string);
        return;
      }
      if (evt.event === 'reasoning_delta') {
        setRetryStatus(null);
        applyReasoningDelta(evt.data as string);
        return;
      }
      if (evt.event === 'plan_mode_interaction') {
        setPlanModePending(false);
        setPlanModeStreamingInteraction(null);
        planModeCallIdsRef.current.delete(evt.data.call_id);
        setPlanModeInteraction(evt.data.arguments);
        setMessages((current) => upsertToolOnMessages(
          current,
          {
            call_id: evt.data.call_id,
            name: 'plan_mode_interaction',
            arguments: evt.data.arguments,
            arguments_text: JSON.stringify(evt.data.arguments),
            phase: 'executing',
            status: 'completed',
            result: {
              runtime: 'builtin_plan_mode',
              structured_content: evt.data.arguments,
            },
          },
          activeStreamRef.current.agentId,
          activeStreamRef.current.conversationId,
        ));
        return;
      }
      if (evt.event === 'usage') {
        setConversationUsage(modelUsageToConversationUsage(evt.data));
        return;
      }
      if (evt.event === 'context_compacted') {
        const event = evt.data as ContextCompactionEvent;
        setConversationUsage((current) => applyContextCompactionUsage(current, event));
        setMessages((current) => [...current, {
          id: '',
          agent_id: activeStreamRef.current.agentId,
          conversation_id: activeStreamRef.current.conversationId,
          role: 'assistant' as const,
          content: '',
          status: 'done' as const,
          created_at: event.created_at,
          clientId: genClientId(),
          system_event: { type: 'context_compacted' as const, ...event },
        }]);
        return;
      }
      if (evt.event === 'assistant') {
        // A successful model response ends the current retry budget. The next
        // model turn will receive its own waiting_for_model phase and start at
        // zero again.
        setRetryStatus(null);
        const msg = toUiMessage(evt.data as Parameters<typeof toUiMessage>[0]);
        if (msg.usage) setConversationUsage(modelUsageToConversationUsage(msg.usage));
        setMessages((current) => mergeAssistantEvent(current, msg));
        return;
      }
      if (evt.event === 'tool_call_started') {
        if (evt.data.name === 'plan_mode_interaction') {
          planModeCallIdsRef.current.add(evt.data.call_id);
          planModeArgumentsRef.current = '';
          setPlanModeStreamingInteraction(null);
          setPlanModePending(true);
          setRetryStatus(null);
          setRunPhase('executing_tool');
          return;
        }
        setRetryStatus(null);
        setRunPhase('executing_tool');
        const d = evt.data;
        const startedAtMs = readToolStartTime(d.call_id) ?? Date.now();
        writeToolStartTime(d.call_id, startedAtMs);
        const tool: ToolCallState = {
          call_id: d.call_id,
          name: d.name,
          arguments: {},
          arguments_text: '',
          phase: 'generating_arguments',
          started_at_ms: startedAtMs,
          permission_mode: d.permission_mode,
          status: 'running',
        };
        setMessages((current) => upsertToolOnMessages(
          current,
          tool,
          activeStreamRef.current.agentId,
          activeStreamRef.current.conversationId,
        ));
        return;
      }
      if (evt.event === 'tool_call_args_delta') {
        const d = evt.data;
        if (planModeCallIdsRef.current.has(d.call_id)) {
          planModeArgumentsRef.current += d.arguments;
          setPlanModeStreamingInteraction(parsePlanModeInteractionText(planModeArgumentsRef.current));
          return;
        }
        setMessages((current) => patchToolOnMessages(current, d.call_id, (tool) => {
          const argumentsText = (tool.arguments_text ?? '') + d.arguments;
          return {
            ...tool,
            phase: 'generating_arguments',
            arguments_text: argumentsText,
            arguments: parseJsonObject(argumentsText),
          };
        }));
        return;
      }
      if (evt.event === 'tool_call') {
        if (evt.data.name === 'plan_mode_interaction') {
          setPlanModeStreamingInteraction(parsePlanModeInteractionText(JSON.stringify(evt.data.arguments)));
          setPlanModePending(true);
          setRunPhase('executing_tool');
          return;
        }
        setRunPhase('executing_tool');
        const d = evt.data;
        const startedAtMs = readToolStartTime(d.call_id) ?? Date.now();
        writeToolStartTime(d.call_id, startedAtMs);
        const tool: ToolCallState = {
          call_id: d.call_id,
          name: d.name,
          arguments: d.arguments,
          arguments_text: JSON.stringify(d.arguments),
          phase: 'executing',
          started_at_ms: startedAtMs,
          permission_mode: d.permission_mode,
          status: 'running',
        };
        setMessages((current) => upsertToolOnMessages(
          current,
          tool,
          activeStreamRef.current.agentId,
          activeStreamRef.current.conversationId,
        ));
        return;
      }
      if (evt.event === 'tool_result') {
        const d = evt.data;
        clearToolStartTime(d.call_id);
        setMessages((current) => patchToolOnMessages(current, d.call_id, {
          status: d.result.status,
          result: d.result,
        }));
        if (d.result.runtime === 'builtin_read_images' || d.result.runtime === 'builtin_generate_image') {
          const conversationId = activeStreamRef.current.conversationId;
          void readConversationMessages(conversationId)
            .then((page) => {
              const readImagesTool = toUiMessageItems(page.messages)
                .filter(isAssistantMessage)
                .flatMap(listTools)
                .find((tool) => tool.call_id === d.call_id);
              const attachments = readImagesTool?.result?.attachments;
              if (attachments?.length) {
                setMessages((current) => patchToolOnMessages(current, d.call_id, (tool) => ({
                  ...tool,
                  result: { ...tool.result, attachments },
                })));
              }
            })
            .catch(() => {
              // The text result remains visible if the attachment refresh fails.
            });
        }
        return;
      }
      if (evt.event === 'approval_required') {
        setRunPhase('waiting_for_approval');
        const d = evt.data;
        setMessages((current) => patchToolOnMessages(current, d.call_id, (tool) => ({
          ...tool,
          status: 'pending_approval',
          arguments: { ...tool.arguments, ...d },
        })));
        return;
      }
    },
    [
      appendDelta,
      applyReasoningDelta,
      flushPendingDelta,
      runCancelledMessage,
      runInterruptedMessage,
    ],
  );

  const followRun = useCallback(async (
    run: AgentRun,
    agentId: string,
    controller: AbortController,
    requestId: number,
    replayFromStart: boolean,
  ) => {
    activeRunIdRef.current = run.id;
    activeStreamRef.current = { agentId, conversationId: run.conversation_id, responderId: run.agent_id ?? agentId };
    conversationRunSnapshotsRef.current[run.conversation_id] = run.id;
    writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, conversationRunSnapshotsRef.current);
    setRunningConversationIds((current) => new Set(current).add(run.conversation_id));
    setIsSending(true);
    setRunPhase(run.phase ?? 'waiting_for_model');
    setRetryStatus(null);
    if (replayFromStart && run.user_message_id) {
      setMessages((current) => {
        const runStart = current.findIndex(
          (item) => item.id === run.user_message_id,
        );
        return runStart >= 0 ? current.slice(0, runStart + (isUserMessage(current[runStart]) ? 0 : 1)) : current;
      });
    }
    if (agentId.startsWith('group:')) {
      setMessages((current) => {
        const last = current[current.length - 1];
        if (last?.role === 'assistant' && !last.id && last.status === 'streaming') {
          return current.map((item, index) => index === current.length - 1 ? { ...item, agent_id: run.agent_id ?? item.agent_id } : item);
        }
        return [...current, { id: '', agent_id: run.agent_id ?? agentId, conversation_id: run.conversation_id, role: 'assistant' as const, content: '', status: 'streaming' as const, created_at: new Date().toISOString(), clientId: genClientId() }];
      });
    }
    try {
      await streamRunEvents(
        run.id,
        0,
        (event) => {
          if (requestId !== sendRequestIdRef.current) return;
          handleStreamEvent(event);
        },
        controller.signal,
      );
      await loadConversationsForAgent(agentId);
      if (agentId.startsWith('group:') && requestId === sendRequestIdRef.current) {
        const page = await readConversationMessages(run.conversation_id);
        if (requestId === sendRequestIdRef.current) setMessages(toUiMessageItems(page.messages));
      }
      try {
        setConversationUsage(await readConversationUsage(run.conversation_id));
      } catch {
        // Usage refresh is best-effort: a failed request here must not break
        // the finished run, so keep the previous usage snapshot.
      }
      if (requestId === sendRequestIdRef.current) {
        setRunningConversationIds((current) => {
          const next = new Set(current);
          next.delete(run.conversation_id);
          return next;
        });
      }
    } catch (cause) {
      if (requestId === sendRequestIdRef.current && !isAbortError(cause)) {
        flushPendingDelta();
        setRunningConversationIds((current) => {
          const next = new Set(current);
          next.delete(run.conversation_id);
          return next;
        });
        setMessages((current) => interruptActiveRun(current, runInterruptedMessage, 'error'));
        onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.runStreamFailed'));
      }
    } finally {
      if (requestId === sendRequestIdRef.current) {
        sendAbortControllerRef.current = null;
        if (foregroundRequestRef.current?.requestId === requestId) {
          foregroundRequestRef.current = null;
        }
        activeRunIdRef.current = '';
        setRunningConversationIds((current) => {
          const next = new Set(current);
          next.delete(run.conversation_id);
          return next;
        });
        setIsSending(false);
        setRunPhase('idle');
      }
    }
  }, [flushPendingDelta, handleStreamEvent, loadConversationsForAgent, runInterruptedMessage]);

  const takeNextPendingMessage = useCallback((conversationId: string) => {
    const queue = pendingMessagesRef.current;
    const index = queue.findIndex((message) => message.conversationId === conversationId);
    if (index < 0) return undefined;
    const message = queue[index];
    const remaining = queue.filter((_, itemIndex) => itemIndex !== index);
    pendingMessagesRef.current = remaining;
    setPendingMessages(remaining);
    return message;
  }, []);

  const dispatchPendingMessage = useCallback((message: PendingChatMessage) => {
    window.queueMicrotask(() => {
      void sendRef.current?.(
        message.content,
        message.agentId,
        message.isStreamMode,
        message.attachments,
        message.thinkingLevel,
        undefined,
        message.shortcutActions,
        message.planMode,
        message.mentionAgentIds,
        message.goalMode,
      );
    });
  }, []);

  const dispatchNextPendingMessage = useCallback((conversationId: string) => {
    const next = takeNextPendingMessage(conversationId);
    if (next) dispatchPendingMessage(next);
  }, [dispatchPendingMessage, takeNextPendingMessage]);

  const attachActiveRun = useCallback(async (conversationId: string, agentId: string): Promise<boolean> => {
    const resumeRequestId = ++resumeRequestIdRef.current;
    if (foregroundRequestRef.current) return false;
    const run = await readActiveConversationRun(conversationId);
    if (resumeRequestId !== resumeRequestIdRef.current || foregroundRequestRef.current) return false;
    const isCurrentConversation = () => (
      activeAgentIdRef.current === agentId
      && activeConversationIdRef.current === conversationId
    );
    if (!run || run.status !== 'running') {
      if (isCurrentConversation()) dispatchNextPendingMessage(conversationId);
      return false;
    }
    const requestId = ++sendRequestIdRef.current;
    const controller = new AbortController();
    sendAbortControllerRef.current?.abort();
    sendAbortControllerRef.current = controller;
    foregroundRequestRef.current = { requestId, conversationId, agentId };
    await followRun(run, agentId, controller, requestId, true);
    if (requestId === sendRequestIdRef.current && isCurrentConversation()) {
      dispatchNextPendingMessage(conversationId);
    }
    return true;
  }, [dispatchNextPendingMessage, followRun]);

  const resumeActiveRun = useCallback(async (conversationId: string, agentId: string): Promise<void> => {
    await attachActiveRun(conversationId, agentId);
  }, [attachActiveRun]);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      resumeRequestIdRef.current += 1;
      sendRequestIdRef.current += 1;
      sendAbortControllerRef.current?.abort();
      sendAbortControllerRef.current = null;
      foregroundRequestRef.current = null;
      activeRunIdRef.current = '';
      pendingDeltaRef.current = '';
      if (deltaTimerRef.current !== undefined) {
        window.clearTimeout(deltaTimerRef.current);
        deltaTimerRef.current = undefined;
      }
    };
  }, []);

  const send = useCallback(
    async (
      content: string,
      agentId: string,
      isStreamMode: boolean,
      attachments: ImageAttachment[],
      thinkingLevel: ThinkingLevel,
      restartFromMessageId?: string,
      shortcutActions: ChatShortcutAction[] = [],
      planMode = false,
      mentionAgentIds?: string[],
      goalMode?: boolean,
    ) => {
      const requestId = ++sendRequestIdRef.current;
      const controller = new AbortController();
      const firstUserMessage = messagesRef.current.find(isUserMessage);
      // Unsaved bubbles have only a client ID. Replace them locally and send
      // a fresh request; only persisted message IDs may be sent to the server.
      const restartSource = restartFromMessageId
        ? messagesRef.current.find((item) => isUserMessage(item)
          && (item.id === restartFromMessageId || item.clientId === restartFromMessageId))
        : undefined;
      const persistedRestartId = restartSource ? restartSource.id || undefined : restartFromMessageId;
      const isFirstUserMessage = !firstUserMessage
        || (restartFromMessageId !== undefined
          && (firstUserMessage.id === restartFromMessageId || firstUserMessage.clientId === restartFromMessageId));
      const optimisticUserClientId = genClientId();
      const optimisticAssistantClientId = genClientId();
      let targetConversationId = activeConversationId;
      const createMeta = {
        conversationId: activeConversationId,
        agentId,
        cancelled: false,
      };
      pendingCreateRunsRef.current.set(requestId, createMeta);
      sendAbortControllerRef.current?.abort();
      sendAbortControllerRef.current = controller;
      foregroundRequestRef.current = { requestId, conversationId: activeConversationId, agentId };
      setPlanModeInteraction(null);
      setPlanModePending(false);
      setPlanModeStreamingInteraction(null);
      planModeCallIdsRef.current.clear();
      planModeArgumentsRef.current = '';
      setIsSending(true);
      setIsLoadingChat(false);
      setRunPhase('waiting_for_model');
      setRetryStatus(null);
      setMessages((current) => {
        const restartIndex = restartFromMessageId
          ? current.findIndex(
            (item) => isUserMessage(item)
              && (item.id === restartFromMessageId || item.clientId === restartFromMessageId),
          )
          : -1;
        const retained = restartIndex >= 0 ? current.slice(0, restartIndex) : current;
        return [
          ...retained,
          {
            id: '',
            agent_id: agentId,
            conversation_id: activeConversationId,
            role: 'user' as const,
            content,
            shortcut_actions: shortcutActions,
            attachments,
            status: 'done' as const,
            created_at: new Date().toISOString(),
            clientId: optimisticUserClientId,
          },
          {
            id: '',
            agent_id: agentId,
            conversation_id: activeConversationId,
            role: 'assistant' as const,
            content: '',
            reasoning_content: '',
            status: 'streaming' as const,
            created_at: new Date().toISOString(),
            clientId: optimisticAssistantClientId,
          },
        ];
      });

      try {
        let conversationId = activeConversationId;
        if (!conversationId) {
          const created = await createConversation(agentId, {
            title: content.trim().slice(0, 40) || (attachments.length > 0
              ? imageOnlyConversationTitle
              : newConversationTitle),
          });
          setConversations((current) => [
            goalMode !== undefined ? { ...created, goal_mode: goalMode } : created,
            ...current,
          ]);
          conversationId = created.id;
          targetConversationId = created.id;
          createMeta.conversationId = created.id;
          if (foregroundRequestRef.current?.requestId === requestId) {
            foregroundRequestRef.current = { requestId, conversationId: created.id, agentId };
          }
          if (createMeta.cancelled) return;
          if (requestId === sendRequestIdRef.current) {
            suppressNextLoadConversationIdRef.current = created.id;
            setActiveConversationId(created.id);
            writePersistedConversationId(agentId, created.id);
            setMessages((current) => current.map((msg) => (
              msg.clientId === optimisticUserClientId || msg.clientId === optimisticAssistantClientId
                ? { ...msg, conversation_id: conversationId }
                : msg
            )));
            setPendingMessages((current) => {
              if (!current.some((message) => message.conversationId === '' && message.agentId === agentId)) {
                return current;
              }
              const next = current.map((message) => (
                message.conversationId === '' && message.agentId === agentId
                  ? { ...message, conversationId: created.id }
                  : message
              ));
              pendingMessagesRef.current = next;
              return next;
            });
          }
        }

        if (createMeta.cancelled) return;
        if (isFirstUserMessage && content.trim()) {
          const fallbackTitle = content.trim().split(/\s+/).join(' ').slice(0, 40);
          const currentConversation = conversationsRef.current.find((conversation) => conversation.id === conversationId);
          const isPlaceholder = !currentConversation
            || currentConversation.title.trim() === newConversationTitle.trim()
            || currentConversation.title.trim() === 'New Conversation'
            || currentConversation.title.trim() === '新会话';
          if (isPlaceholder) {
            setConversations((current) => current.map((conversation) => (
              conversation.id === conversationId
                ? { ...conversation, title: fallbackTitle }
                : conversation
            )));
          }
        }

        if (requestId === sendRequestIdRef.current) {
          activeStreamRef.current = { agentId, conversationId, responderId: mentionAgentIds?.[0] ?? agentId };
        }
        // The create-run request is intentionally not tied to the UI stream's
        // AbortController: detaching from a conversation must let the server
        // finish creating and persisting the user message.
        const run = await createMessageRun(
          conversationId,
          content,
          isStreamMode,
          attachments,
          thinkingLevel,
          persistedRestartId,
          shortcutActions,
          planMode,
          undefined,
          mentionAgentIds,
          goalMode,
        );
        pendingCreateRunsRef.current.delete(requestId);
        if (!mountedRef.current) return;

        if (createMeta.cancelled) {
          void cancelMessageRun(run.id)
            .then(async () => {
              try {
                setConversationUsage(await readConversationUsage(conversationId));
              } catch {
                // Usage refresh will retry when the conversation is opened again.
              }
              void loadConversationsForAgent(agentId);
            })
            .catch((cause) => {
              onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.cancelRunFailed'));
            });
          return;
        }

        if (isFirstUserMessage && content.trim()) {
          const titleInput = attachments.length > 0
            ? `${content.trim()}\n\n${imageAttachmentTitleNote}`
            : content.trim();
          void generateConversationTitle(conversationId, titleInput, locale)
            .then((updated) => {
              setConversations((current) => current.map((conversation) => (
                conversation.id === updated.id ? updated : conversation
              )));
            })
            .catch(() => {
              // Title generation is best effort; the initial-message fallback is already set.
            });
        }

        if (requestId !== sendRequestIdRef.current) {
          conversationRunSnapshotsRef.current[run.conversation_id] = run.id;
          writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, conversationRunSnapshotsRef.current);
          if (run.status === 'running') {
            setRunningConversationIds((current) => (
              current.has(run.conversation_id) ? current : new Set(current).add(run.conversation_id)
            ));
          }
          const canAttach = () => (
            mountedRef.current
            && foregroundRequestRef.current === null
            && activeAgentIdRef.current === agentId
            && activeConversationIdRef.current === conversationId
          );
          if (canAttach()) {
            // A history load started before the run was ready may still be in
            // flight. It will merge with the live messages once it resolves.
            setIsLoadingChat(false);
            const attached = await attachActiveRun(conversationId, agentId);
            if (!attached && canAttach()) {
              await loadMessages(conversationId);
            }
          }
          return;
        }

        if (foregroundRequestRef.current?.requestId !== requestId) {
          foregroundRequestRef.current = { requestId, conversationId, agentId };
        }
        activeStreamRef.current = { agentId, conversationId, responderId: mentionAgentIds?.[0] ?? agentId };
        if (persistedRestartId) {
          try {
            setConversationUsage(await readConversationUsage(conversationId));
          } catch {
            // The final run refresh below will update the usage summary.
          }
        }
        await followRun(run, agentId, controller, requestId, false);
      } catch (cause) {
        pendingCreateRunsRef.current.delete(requestId);
        if (requestId === sendRequestIdRef.current) {
          setIsSending(false);
          setRunPhase('idle');
          if (!isAbortError(cause)) {
            setMessages((current) => {
              return interruptActiveRun(current, runInterruptedMessage, 'error');
            });
            onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.sendFailed'));
          }
        } else if (!isAbortError(cause)) {
          onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.sendFailed'));
        }
      } finally {
        pendingCreateRunsRef.current.delete(requestId);
        if (requestId === sendRequestIdRef.current) {
          sendAbortControllerRef.current = null;
          if (foregroundRequestRef.current?.requestId === requestId) {
            foregroundRequestRef.current = null;
          }
          setIsSending(false);
          setRunPhase('idle');
          dispatchNextPendingMessage(targetConversationId);
        }
      }
    },
    [
      activeConversationId,
      dispatchNextPendingMessage,
      followRun,
      imageAttachmentTitleNote,
      imageOnlyConversationTitle,
      loadConversationsForAgent,
      loadMessages,
      locale,
      newConversationTitle,
      attachActiveRun,
      runInterruptedMessage,
    ],
  );

  sendRef.current = send;

  const appendOptimisticSteerMessage = useCallback((content: string, attachments: ImageAttachment[] = []) => {
    const clientId = genClientId();
    const stream = activeStreamRef.current;
    const message: UiMessage = {
      id: '',
      agent_id: stream.agentId || activeAgentIdRef.current,
      conversation_id: stream.conversationId || activeConversationIdRef.current,
      role: 'user',
      content,
      attachments,
      status: 'done',
      created_at: new Date().toISOString(),
      clientId,
    };
    setMessages((current) => [...current, message]);
    return clientId;
  }, []);

  const appendContextCompactionEvent = useCallback((
    conversationId: string,
    event: ContextCompactionEvent,
  ) => {
    setConversationUsage((current) => applyContextCompactionUsage(current, event));
    setMessages((current) => {
      if (current.some((item) => (
        item.conversation_id === conversationId
        && item.system_event?.type === 'context_compacted'
        && item.system_event.created_at === event.created_at
      ))) {
        return current;
      }
      const last = current[current.length - 1];
      return [...current, {
        id: '',
        agent_id: activeStreamRef.current.responderId || last?.agent_id || activeStreamRef.current.agentId,
        conversation_id: conversationId,
        role: 'assistant' as const,
        content: '',
        status: 'done' as const,
        created_at: event.created_at,
        clientId: genClientId(),
        system_event: { type: 'context_compacted' as const, ...event },
      }];
    });
  }, []);

  const removeOptimisticMessage = useCallback((clientId: string) => {
    setMessages((current) => current.filter((message) => message.clientId !== clientId));
  }, []);

  const enqueueMessage = useCallback((
    content: string,
    agentId: string,
    isStreamMode: boolean,
    attachments: ImageAttachment[],
    thinkingLevel: ThinkingLevel,
    shortcutActions: ChatShortcutAction[] = [],
    planMode = false,
    mentionAgentIds?: string[],
    goalMode?: boolean,
    conversationId = activeConversationIdRef.current,
  ) => {
    const message: PendingChatMessage = {
      id: genClientId(),
      content,
      attachments,
      agentId,
      conversationId,
      isStreamMode,
      thinkingLevel,
      shortcutActions,
      planMode,
      mentionAgentIds,
      goalMode,
    };
    setPendingMessages((current) => {
      const next = [...current, message];
      pendingMessagesRef.current = next;
      return next;
    });
  }, []);

  const removePendingMessage = useCallback((id: string) => {
    setPendingMessages((current) => {
      const next = current.filter((message) => message.id !== id);
      pendingMessagesRef.current = next;
      return next;
    });
  }, []);

  const movePendingMessage = useCallback((id: string, direction: PendingMessageMoveDirection) => {
    setPendingMessages((current) => {
      const message = current.find((item) => item.id === id);
      if (!message) return current;
      const indexes = current
        .map((item, index) => (item.conversationId === message.conversationId ? index : -1))
        .filter((index) => index >= 0);
      const localIndex = indexes.findIndex((index) => current[index].id === id);
      const targetLocalIndex = direction === 'up' ? localIndex - 1 : localIndex + 1;
      if (localIndex < 0 || targetLocalIndex < 0 || targetLocalIndex >= indexes.length) return current;
      const next = [...current];
      const sourceIndex = indexes[localIndex];
      const targetIndex = indexes[targetLocalIndex];
      [next[sourceIndex], next[targetIndex]] = [next[targetIndex], next[sourceIndex]];
      pendingMessagesRef.current = next;
      return next;
    });
  }, []);

  const hasActiveRun = useCallback(() => Boolean(activeRunIdRef.current), []);

  const steerActiveRun = useCallback(async (content: string, attachments: ImageAttachment[] = []) => {
    const runId = activeRunIdRef.current;
    if (!runId || (!content.trim() && attachments.length === 0)) return;
    const trimmedContent = content.trim();
    const optimisticClientId = appendOptimisticSteerMessage(trimmedContent, attachments);
    try {
      await steerMessageRun(runId, trimmedContent, attachments);
    } catch (cause) {
      removeOptimisticMessage(optimisticClientId);
      onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.guideRunFailed'));
    }
  }, [appendOptimisticSteerMessage, removeOptimisticMessage]);

  const steerPendingMessage = useCallback(async (id: string) => {
    const message = pendingMessagesRef.current.find((item) => item.id === id);
    const runId = activeRunIdRef.current;
    if (!message || !runId || message.conversationId !== activeConversationIdRef.current) return;
    const sameConversationIndex = pendingMessagesRef.current
      .filter((item) => item.conversationId === message.conversationId)
      .findIndex((item) => item.id === id);
    const remaining = pendingMessagesRef.current.filter((item) => item.id !== id);
    pendingMessagesRef.current = remaining;
    setPendingMessages(remaining);
    const optimisticClientId = appendOptimisticSteerMessage(message.content, message.attachments);
    try {
      await steerMessageRun(runId, message.content.trim(), message.attachments ?? []);
    } catch (cause) {
      removeOptimisticMessage(optimisticClientId);
      setPendingMessages((current) => {
        if (current.some((item) => item.id === message.id)) return current;
        const indexes = current
          .map((item, index) => (item.conversationId === message.conversationId ? index : -1))
          .filter((index) => index >= 0);
        const insertAt = sameConversationIndex < indexes.length
          ? indexes[Math.max(sameConversationIndex, 0)]
          : (indexes.length > 0 ? indexes[indexes.length - 1] + 1 : current.length);
        const next = [...current];
        next.splice(insertAt, 0, message);
        pendingMessagesRef.current = next;
        return next;
      });
      onErrorRef.current?.(cause instanceof Error ? cause.message : tRef.current('error.guideRunFailed'));
    }
  }, [appendOptimisticSteerMessage, removeOptimisticMessage]);

  const createNewConversation = useCallback(
    async (agentId: string) => {
      // A just-started run can still look empty until its first message is persisted.
      // Do not reuse that conversation when the user explicitly starts another one.
      const existing = conversations.find((conversation) => (
        isEmptyConversation(conversation)
        && (!isSending || conversation.id !== activeConversationId)
      ));
      if (existing) {
        if (existing.id !== activeConversationId) selectConversation(existing.id);
        return existing;
      }
      const created = await createConversation(agentId, { title: newConversationTitle });
      setConversations((current) => [created, ...current]);
      selectConversation(created.id);
      return created;
    },
    [
      activeConversationId,
      conversations,
      isSending,
      newConversationTitle,
      selectConversation,
    ],
  );

  const removeConversation = useCallback(
    async (conversationId: string, agentId: string) => {
      await deleteConversation(conversationId);
      writeChatDraft(`${agentId}:${conversationId}`, '');
      void writeComposerDraft(`${agentId}:${conversationId}`, null).catch(() => undefined);
      delete conversationSnapshotsRef.current[conversationId];
      delete conversationRunSnapshotsRef.current[conversationId];
      writeJsonStorage(CONVERSATION_SNAPSHOTS_STORAGE_KEY, conversationSnapshotsRef.current);
      writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, conversationRunSnapshotsRef.current);
      updateUnreadConversationIds((current) => ({
        ...current,
        [agentId]: (current[agentId] ?? []).filter((id) => id !== conversationId),
      }));
      setPendingMessages((current) => {
        const next = current.filter((message) => message.conversationId !== conversationId);
        pendingMessagesRef.current = next;
        return next;
      });
      if (conversationId === activeConversationId) {
        setActiveConversationId('');
        setMessages([]);
        setConversationUsage(EMPTY_USAGE);
        setHasOlderMessages(false);
        olderMessagesCursorRef.current = '';
      }
      await loadConversationsForAgent(agentId);
    },
    [activeConversationId, loadConversationsForAgent, updateUnreadConversationIds],
  );

  const setConversationPinned = useCallback(
    async (conversationId: string, isPinned: boolean) => {
      setConversations((current) => sortConversationList(current.map((conversation) => (
        conversation.id === conversationId
          ? { ...conversation, is_pinned: isPinned }
          : conversation
      ))));
      try {
        const updated = await updateConversation(conversationId, { is_pinned: isPinned });
        setConversations((current) => sortConversationList(current.map((conversation) => (
          conversation.id === conversationId ? updated : conversation
        ))));
        return updated;
      } catch (cause) {
        setConversations((current) => sortConversationList(current.map((conversation) => (
          conversation.id === conversationId && conversation.is_pinned === isPinned
            ? { ...conversation, is_pinned: !isPinned }
            : conversation
        ))));
        throw cause;
      }
    },
    [],
  );

  const setConversationGoalMode = useCallback(
    async (conversationId: string, goalMode: boolean) => {
      const current = conversationsRef.current.find((conversation) => conversation.id === conversationId);
      if (!current) return null;
      const updated = await updateConversation(conversationId, {
        is_pinned: current.is_pinned,
        title: current.title,
        goal_mode: goalMode,
      });
      setConversations((list) => list.map((conversation) => (
        conversation.id === updated.id ? updated : conversation
      )));
      return updated;
    },
    [],
  );


  const activePendingMessages = pendingMessages.filter(
    (message) => message.conversationId === activeConversationId,
  );

  return {
    conversations,
    conversationsScopeId,
    activeConversationId,
    selectConversation,
    messages,
    conversationUsage,
    hasOlderMessages,
    isLoadingOlderMessages,
    isLoadingConversations,
    conversationsError,
    isLoadingChat,
    isSending,
    runPhase,
    retryStatus,
    planModeInteraction,
    planModePending,
    planModeStreamingInteraction,
    runningConversationIds,
    unreadConversationIdsByAgent,
    refreshUnreadState,
    markConversationRead,
    loadConversationsForAgent,
    refreshRunningConversations,
    loadMessages,
    appendContextCompactionEvent,
    loadOlderMessages,
    resumeActiveRun,
    detachActiveRun,
    cancelActiveSend,
    pendingMessages: activePendingMessages,
    enqueueMessage,
    movePendingMessage,
    removePendingMessage,
    hasActiveRun,
    steerActiveRun,
    steerPendingMessage,
    clearChat,
    send,
    createNewConversation,
    removeConversation,
    setConversationPinned,
    setConversationGoalMode,
  };
}
