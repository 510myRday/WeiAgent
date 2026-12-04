import { useEffect, useState } from 'react';
import { apiAuthorizationHeaders } from '../apiAuth';

/** Every created URL has one owner and is revoked even if a response arrives late. */
export function useObjectUrl(source: string, enabled: boolean) {
  const [result, setResult] = useState({ source: '', url: '', failed: false });
  useEffect(() => {
    if (!enabled || !source) return;
    const controller = new AbortController();
    let objectUrl = '';
    void fetch(source, { credentials: 'same-origin', headers: apiAuthorizationHeaders(), signal: controller.signal })
      .then((response) => {
        if (!response.ok) throw new Error(response.statusText);
        return response.blob();
      })
      .then((blob) => {
        if (controller.signal.aborted) return;
        objectUrl = URL.createObjectURL(blob);
        setResult({ source, url: objectUrl, failed: false });
      })
      .catch(() => {
        if (!controller.signal.aborted) setResult({ source, url: '', failed: true });
      });
    return () => {
      controller.abort();
      if (objectUrl) URL.revokeObjectURL(objectUrl);
    };
  }, [enabled, source]);
  return enabled && result.source === source ? result : { source, url: '', failed: false };
}
