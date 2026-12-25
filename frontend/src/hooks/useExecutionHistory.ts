import { useCallback, useEffect, useRef, useState } from 'react';

const PAGE_SIZE = 10;

type History<T> = { items: T[]; hasMore: boolean };
type FetchRuns<T> = (id: string, limit: number, before?: string) => Promise<T[]>;

// A single lookahead row avoids an empty final click on exact multiples of ten.
function page<T>(rows: T[]): History<T> {
  return { items: rows.slice(0, PAGE_SIZE), hasMore: rows.length > PAGE_SIZE };
}

function refreshHead<T extends { id: string }>(current: History<T>, rows: T[]): History<T> {
  if (current.items.length <= PAGE_SIZE || rows.length <= PAGE_SIZE) return page(rows);
  // Poll only the newest page. Join at the lookahead row so arrivals never displace expanded history.
  const boundary = current.items.findIndex(item => item.id === rows[PAGE_SIZE].id);
  if (boundary < 0) return page(rows);
  return { items: [...rows.slice(0, PAGE_SIZE), ...current.items.slice(boundary)], hasMore: current.hasMore };
}

export function useExecutionHistory<T extends { id: string }>(
  id: string | undefined, fetchRuns: FetchRuns<T>, fallbackError: string,
) {
  const [history, setHistory] = useState<History<T>>(() => page([]));
  const [loading, setLoading] = useState(Boolean(id));
  const [error, setError] = useState('');
  const [loadingMore, setLoadingMore] = useState(false);
  const [moreFailed, setMoreFailed] = useState(false);
  const request = useRef(0);
  const pendingPage = useRef<Promise<T[]>>();
  const invalidate = useCallback(() => { ++request.current; }, []);

  const refresh = useCallback(async () => {
    if (!id) return;
    const version = ++request.current;
    try {
      const rows = await fetchRuns(id, PAGE_SIZE + 1);
      if (version !== request.current) return;
      setHistory(current => refreshHead(current, rows));
      setError('');
    } catch (cause) {
      if (version !== request.current) return;
      setError(cause instanceof Error ? cause.message : fallbackError);
    }
    setLoading(false);
  }, [id, fetchRuns, fallbackError]);

  useEffect(() => {
    setHistory(page([]));
    setLoading(Boolean(id));
    setError('');
    setLoadingMore(false);
    setMoreFailed(false);
    void refresh();
    return () => {
      invalidate();
      pendingPage.current = undefined;
    };
  }, [id, invalidate, refresh]);

  async function loadMore() {
    const before = history.items.at(-1)?.id;
    if (!id || !history.hasMore || !before || pendingPage.current) return;
    const pending = fetchRuns(id, PAGE_SIZE + 1, before);
    pendingPage.current = pending;
    setLoadingMore(true);
    setMoreFailed(false);
    try {
      const rows = await pending;
      if (pendingPage.current !== pending) return;
      // Older servers can return the entire history, including the cursor.
      const start = rows.findIndex(item => item.id === before) + 1;
      const next = page(rows.slice(start));
      setHistory(current => {
        const boundary = current.items.findIndex(item => item.id === before);
        if (boundary < 0) return current;
        return { items: [...current.items.slice(0, boundary + 1), ...next.items], hasMore: next.hasMore };
      });
    } catch {
      if (pendingPage.current === pending) setMoreFailed(true);
    } finally {
      if (pendingPage.current === pending) {
        pendingPage.current = undefined;
        setLoadingMore(false);
      }
    }
  }

  function updateRun(run: T) {
    setHistory(current => {
      const items = current.items.some(item => item.id === run.id)
        ? current.items.map(item => item.id === run.id ? run : item)
        : [run, ...current.items];
      if (current.items.length <= PAGE_SIZE && items.length > PAGE_SIZE) return page(items);
      return { ...current, items };
    });
  }

  return {
    items: history.items, loading, error, refresh, invalidate, updateRun,
    more: { hasMore: history.hasMore, loadingMore, moreFailed, loadMore },
  };
}
