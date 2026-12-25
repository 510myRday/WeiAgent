import { useEffect, useState } from 'react';
import { Check, CircleAlert, Clock, LoaderCircle, RotateCcw, Save } from 'lucide-react';

import type { AutoSaveStatus } from '../../hooks/useSerializedAutoSave';

export type { AutoSaveStatus };

interface AutoSaveIndicatorProps {
  status: AutoSaveStatus;
  t: (path: string) => string;
  onRetry?: () => void;
  persistent?: boolean;
}

const SAVED_STATUS_VISIBILITY_MS = 1800;

/** Persistent indicators also show idle and last saved states between edits. */
export function AutoSaveIndicator({ status, t, onRetry, persistent = false }: AutoSaveIndicatorProps) {
  const [showSavedStatus, setShowSavedStatus] = useState(status === 'saved');

  useEffect(() => {
    if (persistent) return;
    if (status !== 'saved') {
      setShowSavedStatus(false);
      return;
    }

    setShowSavedStatus(true);
    const timer = window.setTimeout(() => setShowSavedStatus(false), SAVED_STATUS_VISIBILITY_MS);
    return () => window.clearTimeout(timer);
  }, [persistent, status]);

  if (!persistent && (status === 'idle' || (status === 'saved' && !showSavedStatus))) return null;

  const Icon = {
    idle: Save,
    saving: LoaderCircle,
    pending: Clock,
    error: CircleAlert,
    invalid: CircleAlert,
    saved: Check,
  }[status];

  return (
    <span className={`auto-save-status is-${status}`} role="status" aria-live="polite">
      <Icon size={15} aria-hidden="true" className={status === 'saving' ? 'is-spinning' : undefined} />
      {t(`tools.autoSave.${status}`)}
      {status === 'error' && onRetry ? (
        <button className="auto-save-retry" type="button" onClick={onRetry}>
          <RotateCcw size={13} />
          {t('common.retry')}
        </button>
      ) : null}
    </span>
  );
}
