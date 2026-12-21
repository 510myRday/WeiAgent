import { useEffect, useState } from 'react';
import { apiAuthorizationHeaders } from '../apiAuth';

interface CachedObjectUrl {
  refs: number;
  controller: AbortController;
  promise: Promise<string>;
  url: string;
}

const objectUrlCache = new Map<string, CachedObjectUrl>();

function makeLease(source: string, entry: CachedObjectUrl) {
  let released = false;
  return {
    promise: entry.promise,
    release() {
      if (released) return;
      released = true;
      entry.refs -= 1;
      if (entry.refs > 0) return;
      entry.controller.abort();
      if (entry.url) URL.revokeObjectURL(entry.url);
      if (objectUrlCache.get(source) === entry) objectUrlCache.delete(source);
    },
  };
}

/**
 * Protected images are fetched once per source. Components that render the same
 * image (lists, thumbnails, dialogs) share one Blob URL; it is revoked as soon
 * as the last owner unmounts or switches source.
 */
function acquireObjectUrl(source: string) {
  const existing = objectUrlCache.get(source);
  if (existing) {
    existing.refs += 1;
    return makeLease(source, existing);
  }

  const controller = new AbortController();
  const entry: CachedObjectUrl = {
    refs: 1,
    controller,
    promise: Promise.resolve(''),
    url: '',
  };
  entry.promise = fetch(source, {
    credentials: 'same-origin',
    headers: apiAuthorizationHeaders(),
    signal: controller.signal,
  })
    .then((response) => {
      if (!response.ok) throw new Error(response.statusText);
      return response.blob();
    })
    .then((blob) => {
      if (controller.signal.aborted) throw new Error('Aborted');
      entry.url = URL.createObjectURL(blob);
      return entry.url;
    })
    .catch((error: unknown) => {
      if (objectUrlCache.get(source) === entry) objectUrlCache.delete(source);
      throw error;
    });
  objectUrlCache.set(source, entry);
  return makeLease(source, entry);
}

/** Every created URL has ref-counted owners and is revoked even if a response arrives late. */
export function useObjectUrl(source: string, enabled: boolean) {
  const [result, setResult] = useState({ source: '', url: '', failed: false });
  useEffect(() => {
    if (!enabled || !source) return;
    let active = true;
    const lease = acquireObjectUrl(source);
    void lease.promise
      .then((url) => {
        if (active) setResult({ source, url, failed: false });
      })
      .catch(() => {
        if (active) setResult({ source, url: '', failed: true });
      });
    return () => {
      active = false;
      lease.release();
    };
  }, [enabled, source]);
  return enabled && result.source === source ? result : { source, url: '', failed: false };
}
