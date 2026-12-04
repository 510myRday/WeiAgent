import { useCallback, useRef } from 'react';
import { useFeedback } from '../components/ui/FeedbackProvider';
import { useI18n } from '../i18n';

/** One close contract for X, Escape and Cancel on editors that discard input. */
export function useConfirmClose(dirty: boolean | (() => boolean), busy: boolean, onClose: () => void, discard?: () => void) {
  const { confirm } = useFeedback();
  const { t } = useI18n();
  const latest = useRef({ dirty, busy, onClose, discard });
  latest.current = { dirty, busy, onClose, discard };
  const pending = useRef(false);
  return useCallback(async () => {
    const value = latest.current;
    if (value.busy || pending.current) return;
    const changed = typeof value.dirty === 'function' ? value.dirty() : value.dirty;
    pending.current = true;
    try {
      if (changed && !await confirm({ title: t('ux.discardDraft'), message: t('ux.discardDraftHint'), confirmLabel: t('ux.discardDraft'), tone: 'warning' })) return;
      value.discard?.();
      value.onClose();
    } finally { pending.current = false; }
  }, [confirm, t]);
}
