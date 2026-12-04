import { useSyncExternalStore } from 'react';
import { useViewActive } from './useViewActivity';

let now = Date.now();
let timer: number | undefined;
const listeners = new Set<() => void>();

function tick() {
  window.clearTimeout(timer);
  timer = undefined;
  if (!listeners.size || document.hidden) return;
  now = Date.now();
  listeners.forEach((listener) => listener());
  timer = window.setTimeout(tick, 1000 - now % 1000);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  if (listeners.size === 1) {
    document.addEventListener('visibilitychange', tick);
    tick();
  }
  return () => {
    listeners.delete(listener);
    if (!listeners.size) {
      window.clearTimeout(timer);
      timer = undefined;
      document.removeEventListener('visibilitychange', tick);
    }
  };
}
const getSnapshot = () => now;
const noSubscription = () => () => {};

/** One clock for all visible countdowns, with no timers while the tab is hidden. */
export function useNow(enabled = true) {
  const active = useViewActive();
  return useSyncExternalStore(enabled && active ? subscribe : noSubscription, getSnapshot, getSnapshot);
}
