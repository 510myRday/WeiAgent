import { useCallback, useEffect, useRef, useState } from 'react';
import { mapConcurrent } from '../../utils/async';
import { listTasks, taskSummary } from '../../api';
import { useI18n } from '../../i18n';
import { usePolling } from '../../hooks/usePolling';
import { useDebouncedValue } from '../../hooks/useDebouncedValue';
import type { AssistantTask, AssistantTaskSummary, AssistantTaskView } from '../../types';
import { TASK_PAGE_SIZE } from './taskPresentation';

const EMPTY_SUMMARY: AssistantTaskSummary = {
  automatic: 0, open: 0, done: 0, total: 0, today: 0, added_today: 0, completed_today: 0,
};

/** A query owns its responses. Late searches, polling and page loads cannot replace a newer query. */
export function useTaskList(view: AssistantTaskView | null, search: string) {
  const { t } = useI18n();
  const settledSearch = useDebouncedValue(search.trim(), 200);
  const key = JSON.stringify([view, settledSearch]);
  const [pagination, setPagination] = useState({ key, pages: 1 });
  const pages = pagination.key === key ? pagination.pages : 1;
  const [snapshot, setSnapshot] = useState({ key: '', items: [] as AssistantTask[], more: false, loading: true, error: '' });
  const [summary, setSummary] = useState(EMPTY_SUMMARY);
  const [summaryError, setSummaryError] = useState('');
  const [summaryLoaded, setSummaryLoaded] = useState(false);
  const queryRef = useRef(key);
  const request = useRef(0);
  const summaryRequest = useRef(0);
  const alive = useRef(true);
  queryRef.current = key;

  useEffect(() => {
    alive.current = true;
    return () => { alive.current = false; request.current += 1; summaryRequest.current += 1; };
  }, []);

  const refreshSummary = useCallback(async () => {
    const version = ++summaryRequest.current;
    try {
      const next = await taskSummary();
      if (alive.current && version === summaryRequest.current) { setSummary(next); setSummaryError(''); setSummaryLoaded(true); }
    } catch (error) {
      if (alive.current && version === summaryRequest.current) setSummaryError(error instanceof Error ? error.message : t('tasks.loadFailed'));
    }
  }, [t]);

  const refresh = useCallback(async () => {
    if (!view) return;
    const version = ++request.current;
    setSnapshot((current) => ({ ...current, loading: true }));
    try {
      const offsets = Array.from({ length: pages }, (_, page) => page * TASK_PAGE_SIZE);
      const chunks = await mapConcurrent(offsets, 4, async (offset) => {
        if (!alive.current || request.current !== version || queryRef.current !== key) return [];
        return listTasks({ view, search: settledSearch || undefined, limit: TASK_PAGE_SIZE, offset });
      });
      if (!alive.current || request.current !== version || queryRef.current !== key) return;
      const items = [...new Map(chunks.flat().map((task) => [task.seq, task])).values()];
      setSnapshot({ key, items, more: chunks[chunks.length - 1].length === TASK_PAGE_SIZE, loading: false, error: '' });
    } catch (error) {
      if (!alive.current || request.current !== version || queryRef.current !== key) return;
      setSnapshot((current) => ({
        key, items: current.key === key ? current.items : [], more: current.key === key && current.more,
        loading: false, error: error instanceof Error ? error.message : t('tasks.loadFailed'),
      }));
    }
  }, [key, pages, settledSearch, t, view]);

  useEffect(() => { void refresh(); return () => { request.current += 1; }; }, [refresh]);
  useEffect(() => { void refreshSummary(); }, [refreshSummary]);
  usePolling(refresh, snapshot.items.some((task) => task.last_run?.status === 'running') ? 3000 : 20_000, Boolean(view), false);
  usePolling(refreshSummary, 20_000, true, false);

  const current = snapshot.key === key;
  return {
    tasks: current ? snapshot.items : [],
    loading: !current || snapshot.loading,
    searching: search.trim() !== settledSearch,
    error: current ? snapshot.error : '',
    hasMore: current && snapshot.more,
    summary, summaryError, summaryLoaded,
    refresh, refreshSummary,
    refreshAll: async () => { await Promise.all([refresh(), refreshSummary()]); },
    loadMore: () => setPagination({ key, pages: pages + 1 }),
  };
}
