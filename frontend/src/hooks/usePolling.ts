import { useEffect, useRef } from 'react';

/** Serial, visibility-aware polling. Slow requests never build up a queue. */
export function usePolling(refresh: () => Promise<unknown>, intervalMs: number, enabled = true, immediate = true) {
  const refreshRef = useRef(refresh);
  refreshRef.current = refresh;
  useEffect(() => enabled ? pollWhileVisible(() => refreshRef.current(), intervalMs, immediate) : undefined, [enabled, immediate, intervalMs]);
}

export function pollWhileVisible(refresh: () => Promise<unknown>, intervalMs: number, immediate = true) {
  let disposed = false;
  let running = false;
  let timer: number | undefined;
  const run = async () => {
    if (disposed || running || document.hidden) return;
    window.clearTimeout(timer);
    running = true;
    try { await refresh(); }
    catch { /* Callers own visible error and stale-data feedback. */ }
    finally {
      running = false;
      if (!disposed && !document.hidden) timer = window.setTimeout(() => void run(), intervalMs);
    }
  };
  const onVisibility = () => {
    window.clearTimeout(timer);
    if (!document.hidden) void run();
  };
  if (immediate) void run();
  else timer = window.setTimeout(() => void run(), intervalMs);
  document.addEventListener('visibilitychange', onVisibility);
  return () => {
    disposed = true;
    window.clearTimeout(timer);
    document.removeEventListener('visibilitychange', onVisibility);
  };
}
