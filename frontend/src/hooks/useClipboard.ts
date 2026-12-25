import { useCallback, useEffect, useRef, useState } from 'react';

import { useFeedback } from '../components/ui';
import { useI18n } from '../i18n';

async function writeClipboardText(text: string) {
  if (navigator.clipboard?.writeText) {
    await navigator.clipboard.writeText(text);
    return;
  }

  const textarea = document.createElement('textarea');
  textarea.value = text;
  textarea.setAttribute('readonly', '');
  textarea.style.position = 'fixed';
  textarea.style.opacity = '0';
  const previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  document.body.appendChild(textarea);
  try {
    textarea.select();
    if (!document.execCommand('copy')) throw new Error('Clipboard copy failed');
  } finally {
    textarea.remove();
    previousFocus?.focus({ preventScroll: true });
  }
}

export function useClipboard(resetDelayMs = 1600) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [copied, setCopied] = useState(false);
  const resetTimerRef = useRef<number | undefined>(undefined);
  const mountedRef = useRef(true);

  useEffect(() => {
    mountedRef.current = true;
    return () => {
      mountedRef.current = false;
      if (resetTimerRef.current !== undefined) {
        window.clearTimeout(resetTimerRef.current);
      }
    };
  }, []);

  const copy = useCallback(async (text: string, successMessage?: string) => {
    if (!text) return false;
    try {
      await writeClipboardText(text);
      if (!mountedRef.current) return true;
      setCopied(true);
      toast.success(successMessage ?? t('notification.copied'));
      if (resetTimerRef.current !== undefined) {
        window.clearTimeout(resetTimerRef.current);
      }
      resetTimerRef.current = window.setTimeout(() => {
        resetTimerRef.current = undefined;
        setCopied(false);
      }, resetDelayMs);
      return true;
    } catch {
      if (!mountedRef.current) return false;
      setCopied(false);
      toast.error(t('notification.copyFailed'));
      return false;
    }
  }, [resetDelayMs, t, toast]);

  return { copied, copy };
}
