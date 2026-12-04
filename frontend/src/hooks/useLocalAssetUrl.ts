import { useState } from 'react';

import { useObjectUrl } from './useObjectUrl';

export function isLocalAssetSource(source: string): boolean {
  return /^file:\/\//i.test(source)
    || /^[a-z]:[\\/]/i.test(source)
    || /^\\\\/.test(source)
    || /^\/(?!\/)/.test(source);
}

export function useLocalAssetUrl(source: string, proxyUrl?: string | null): { displaySource: string; failed: boolean; onError: () => void } {
  const normalized = source.trim();
  const normalizedProxy = proxyUrl?.trim() ?? '';
  const [failedSource, setFailedSource] = useState('');
  const protectedSource = isLocalAssetSource(normalized) || Boolean(normalizedProxy);
  const query = new URLSearchParams(isLocalAssetSource(normalized)
    ? { path: normalized }
    : { url: normalized, proxy_url: normalizedProxy });
  const endpoint = isLocalAssetSource(normalized) ? '/api/assets/local' : '/api/assets/remote';
  const result = useObjectUrl(`${endpoint}?${query.toString()}`, protectedSource && Boolean(normalized));
  const displaySource = protectedSource ? result.url : normalized;

  return {
    displaySource,
    failed: result.failed || failedSource === normalized,
    onError: () => setFailedSource(normalized),
  };
}
