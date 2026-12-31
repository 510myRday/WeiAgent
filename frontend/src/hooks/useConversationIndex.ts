import { useCallback, useEffect, useRef, useState } from 'react';
import { listActiveAgentRuns, listConversations } from '../api';
import { useI18n } from '../i18n';
import type { AgentRun, Conversation } from '../types';
import { mapConcurrent } from '../utils/async';
import { readPersistedConversationId, writePersistedConversationId } from '../utils/navigationState';
import {
  CONVERSATION_SNAPSHOTS_STORAGE_KEY,
  CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY,
  UNREAD_CONVERSATIONS_STORAGE_KEY,
  readUnreadConversations,
  readJsonStorage,
  sortConversationList,
  writeJsonStorage,
  type ConversationSnapshotMap,
  type ConversationRunSnapshotMap,
} from './conversationStorage';

function loadScope(id: string) {
  return Promise.allSettled([listConversations(id), listActiveAgentRuns(id)]);
}

function sameConversation(a: Conversation, b: Conversation) {
  return a.id === b.id && a.agent_id === b.agent_id && a.title === b.title
    && a.created_at === b.created_at && a.updated_at === b.updated_at
    && a.message_count === b.message_count && a.is_pinned === b.is_pinned
    && a.goal_mode === b.goal_mode && a.active_task_count === b.active_task_count;
}

function readSnapshots() {
  return {
    counts: readJsonStorage<ConversationSnapshotMap>(CONVERSATION_SNAPSHOTS_STORAGE_KEY, {}),
    runs: readJsonStorage<ConversationRunSnapshotMap>(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, {}),
    unread: readUnreadConversations(),
  };
}

/** Own selection, list loading and unread baselines independently of streaming. */
export function useConversationIndex(activeAgentId: string, onError?: (message: string) => void, transcriptVisible = true) {
  const { t } = useI18n();
  const [conversations, setConversations] = useState<Conversation[]>([]);
  const [conversationsScopeId, setConversationsScopeId] = useState('');
  const [activeConversationId, setActiveConversationId] = useState('');
  const [isLoadingConversations, setIsLoadingConversations] = useState(false);
  const [conversationsError, setConversationsError] = useState('');
  const [runningConversationIds, setRunningConversationIds] = useState<Set<string>>(() => new Set());
  const [snapshots] = useState(readSnapshots);
  const [unreadConversationIdsByAgent, setUnread] = useState(snapshots.unread);
  const visibleConversationId = transcriptVisible ? activeConversationId : '';
  const current = useRef({ activeAgentId, activeConversationId, visibleConversationId, onError, t });
  current.current = { activeAgentId, activeConversationId, visibleConversationId, onError, t };
  const pollVersion = useRef(0);
  const indexed = useRef(new Map<string, { revision: string; ids: string[] }>());
  const lastComplete = useRef('');
  const loadVersion = useRef(0);
  const foreground = useRef<{ id: string; request: ReturnType<typeof loadScope> }>();

  const invalidate = useCallback(() => {
    ++pollVersion.current;
    ++loadVersion.current;
    foreground.current = undefined;
    indexed.current.clear();
    lastComplete.current = '';
  }, []);
  useEffect(() => invalidate, [invalidate]);

  const clearIndex = useCallback(() => {
    invalidate();
    setConversations([]);
    setConversationsScopeId('');
    setActiveConversationId('');
    setRunningConversationIds(new Set());
    setIsLoadingConversations(false);
    setConversationsError('');
  }, [invalidate]);

  const persistSnapshots = useCallback(() => {
    writeJsonStorage(CONVERSATION_SNAPSHOTS_STORAGE_KEY, snapshots.counts);
    writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, snapshots.runs);
  }, [snapshots]);

  const updateUnread = useCallback((id: string, ids: Set<string>) => {
    const previous = snapshots.unread[id] ?? [];
    if (ids.size === previous.length && previous.every((item) => ids.has(item))) return;
    const next = { ...snapshots.unread };
    if (ids.size) next[id] = [...ids];
    else delete next[id];
    snapshots.unread = next;
    writeJsonStorage(UNREAD_CONVERSATIONS_STORAGE_KEY, next);
    setUnread(next);
  }, [snapshots]);

  const markConversationRead = useCallback((id: string, conversationId: string) => {
    if (!id || !conversationId) return;
    const ids = new Set(snapshots.unread[id]);
    ids.delete(conversationId);
    updateUnread(id, ids);
    // Preserve the last observed count. An idle revision can skip the next
    // poll, and an arrival after switching away must still be detectable.
  }, [snapshots, updateUnread]);

  useEffect(() => {
    markConversationRead(activeAgentId, visibleConversationId);
  }, [activeAgentId, visibleConversationId, markConversationRead]);

  const forgetConversation = useCallback((id: string, conversationId: string) => {
    ++pollVersion.current;
    markConversationRead(id, conversationId);
    indexed.current.delete(id);
    delete snapshots.counts[conversationId];
    writeJsonStorage(CONVERSATION_SNAPSHOTS_STORAGE_KEY, snapshots.counts);
    delete snapshots.runs[conversationId];
    writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, snapshots.runs);
  }, [markConversationRead, snapshots]);

  const rememberRun = useCallback((run: AgentRun) => {
    ++pollVersion.current;
    indexed.current.delete(current.current.activeAgentId);
    snapshots.runs[run.conversation_id] = run.id;
    writeJsonStorage(CONVERSATION_RUN_SNAPSHOTS_STORAGE_KEY, snapshots.runs);
  }, [snapshots]);

  const applyScope = useCallback((id: string, [list, runs]: Awaited<ReturnType<typeof loadScope>>) => {
    const active = current.current.activeAgentId === id;
    if (active && runs.status === 'fulfilled') {
      const next = new Set(runs.value.map((run) => run.conversation_id));
      setRunningConversationIds((previous) => (
        previous.size === next.size && [...next].every((key) => previous.has(key)) ? previous : next
      ));
    }
    if (list.status !== 'fulfilled') return;
    const sorted = active ? sortConversationList(list.value) : list.value;
    if (active) {
      setConversations((previous) => previous.length === sorted.length
        && previous.every((item, index) => sameConversation(item, sorted[index])) ? previous : sorted);
      setConversationsScopeId(id);
    }
    // A failed run lookup is not evidence that any run finished.
    if (runs.status === 'fulfilled') {
      const runIds = new Map(runs.value.map((run) => [run.conversation_id, run.id]));
      const unread = new Set<string>();
      const previous = new Set(snapshots.unread[id]);
      for (const conversation of list.value) {
        const key = conversation.id;
        const visible = active && key === current.current.visibleConversationId;
        const count = snapshots.counts[key];
        const run = runIds.get(key);
        const finished = snapshots.runs[key] !== undefined && snapshots.runs[key] !== run;
        // A conversation can be created and finish between two revision checks.
        // Only count new IDs once we have a baseline for this scope.
        const increased = (count !== undefined || indexed.current.has(id))
          && conversation.message_count > (count ?? 0);
        if (!visible && (previous.has(key) || finished || (increased && !run))) unread.add(key);
        // Preserve the pre-run count until a background turn finishes.
        if (!run || visible || count === undefined) snapshots.counts[key] = conversation.message_count;
        if (run) snapshots.runs[key] = run;
        else delete snapshots.runs[key];
      }
      updateUnread(id, unread);
    }
    return sorted;
  }, [snapshots, updateUnread]);

  const loadConversationsForAgent = useCallback(async (id: string) => {
    if (id !== current.current.activeAgentId) return;
    indexed.current.delete(id);
    const version = ++loadVersion.current;
    ++pollVersion.current;
    setIsLoadingConversations(true);
    setConversationsError('');
    const request = loadScope(id);
    foreground.current = { id, request };
    const result = await request;
    if (version !== loadVersion.current) return;
    foreground.current = undefined;
    setIsLoadingConversations(false);
    const { activeAgentId, activeConversationId, onError, t } = current.current;
    if (id !== activeAgentId) return;
    const sorted = applyScope(id, result);
    if (sorted) {
      persistSnapshots();
      const stored = readPersistedConversationId(id);
      const selected = sorted.find((item) => item.id === activeConversationId)
        ?? sorted.find((item) => item.id === stored) ?? sorted[0];
      setActiveConversationId(selected?.id ?? '');
      writePersistedConversationId(id, selected?.id ?? '');
    }
    const [list, runs] = result;
    if (list.status === 'rejected') {
      const message = list.reason instanceof Error ? list.reason.message : t('error.loadConversationsFailed');
      setConversationsError(message);
      onError?.(message);
    }
    if (runs.status === 'rejected') {
      onError?.(runs.reason instanceof Error ? runs.reason.message : t('error.loadActiveRunsFailed'));
    }
  }, [applyScope, persistSnapshots]);

  const refreshUnreadState = useCallback(async (
    ids: string[], complete = false, signal?: AbortSignal, revisions: Record<string, string> = {},
  ) => {
    const version = ++pollVersion.current;
    const pending = foreground.current;
    const scopes = [...new Set(ids.filter(Boolean))];
    const scopeKey = scopes.join('\n');
    const changed = scopes.filter((id) => !revisions[id] || indexed.current.get(id)?.revision !== revisions[id]);
    if (!changed.length && (!complete || lastComplete.current === scopeKey)) return undefined;
    const results = await mapConcurrent(changed, 4, async (id) => {
      if (signal?.aborted || version !== pollVersion.current) return undefined;
      // Share the initial request only. A foreground reload after a write
      // must always see fresh data and supersede any older poll.
      const shared = pending?.id === id;
      return { id, shared, result: await (shared ? pending.request : loadScope(id)) };
    });
    if (signal?.aborted || version !== pollVersion.current) return undefined;
    const snapshot = new Map<string, Conversation[]>();
    for (const entry of results) {
      if (!entry) continue;
      const { id, result, shared } = entry;
      if (!shared) applyScope(id, result);
      indexed.current.delete(id);
      if (result[0].status === 'fulfilled') {
        const list = result[0].value;
        snapshot.set(id, list);
        // A shared load may have started before the revision was read.
        // Both list and run state must be current before skipping future polls.
        if (!shared && revisions[id] && result[1].status === 'fulfilled') {
          indexed.current.set(id, { revision: revisions[id], ids: list.map((item) => item.id) });
        }
      }
    }
    // Never prune persisted baselines during startup or partial failures.
    if (complete && scopes.length && results.every((entry) => entry?.result.every((part) => part.status === 'fulfilled'))) {
      lastComplete.current = scopeKey;
      const included = new Set(scopes);
      for (const id of indexed.current.keys()) if (!included.has(id)) indexed.current.delete(id);
      const listed = new Set<string>();
      for (const list of snapshot.values()) for (const item of list) listed.add(item.id);
      for (const [id, entry] of indexed.current) {
        if (!snapshot.has(id)) for (const key of entry.ids) listed.add(key);
      }
      for (const map of [snapshots.counts, snapshots.runs]) {
        for (const key of Object.keys(map)) if (!listed.has(key)) delete map[key];
      }
      for (const id of Object.keys(snapshots.unread)) {
        if (!included.has(id)) updateUnread(id, new Set());
      }
    }
    persistSnapshots();
    return snapshot;
  }, [applyScope, persistSnapshots, snapshots, updateUnread]);

  return {
    activeConversationId, setActiveConversationId, conversations, setConversations, conversationsScopeId,
    isLoadingConversations, conversationsError, runningConversationIds, setRunningConversationIds,
    unreadConversationIdsByAgent, markConversationRead, forgetConversation, rememberRun, clearIndex,
    refreshUnreadState, loadConversationsForAgent,
  };
}
