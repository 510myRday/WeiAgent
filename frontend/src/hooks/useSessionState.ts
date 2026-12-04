import { useCallback, useEffect, useState, type Dispatch, type SetStateAction } from 'react';

const PREFIX = 'weiagent:session:';

/** For non-secret view state and small forms; never store credentials here. */
export function readSessionValue<T>(key: string, fallback: T): T {
  try {
    const raw = sessionStorage.getItem(PREFIX + key);
    if (raw === null) return fallback;
    const value: unknown = JSON.parse(raw);
    if (fallback === null) return value === null || typeof value === 'object' ? value as T : fallback;
    if (Array.isArray(fallback)) return Array.isArray(value) ? value as T : fallback;
    if (typeof value !== typeof fallback || (typeof fallback === 'object' && (value === null || Array.isArray(value)))) return fallback;
    return value as T;
  } catch {
    return fallback;
  }
}

export function writeSessionValue(key: string, value: unknown) {
  try {
    if (value === undefined) sessionStorage.removeItem(PREFIX + key);
    else sessionStorage.setItem(PREFIX + key, JSON.stringify(value));
  } catch {
    // Restricted or full storage must not interrupt editing.
  }
}

export function useSessionState<T>(key: string, initial: T): [T, Dispatch<SetStateAction<T>>] {
  const [snapshot, setSnapshot] = useState(() => ({ key, value: readSessionValue(key, initial) }));
  let value = snapshot.value;
  if (snapshot.key !== key) {
    value = readSessionValue(key, initial);
    setSnapshot({ key, value });
  }
  const setValue = useCallback<Dispatch<SetStateAction<T>>>((action) => {
    setSnapshot((current) => {
      const value = typeof action === 'function' ? (action as (previous: T) => T)(current.value) : action;
      return current.key === key && Object.is(current.value, value) ? current : { key, value };
    });
  }, [key]);
  useEffect(() => {
    if (snapshot.key === key) writeSessionValue(key, snapshot.value);
  }, [key, snapshot]);
  return [value, setValue];
}
