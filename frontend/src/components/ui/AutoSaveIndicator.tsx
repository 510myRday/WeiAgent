import { useEffect, useState } from 'react';
import { Check, CircleAlert, Clock, LoaderCircle, RotateCcw } from 'lucide-react';

import type { AutoSaveStatus } from '../../hooks/useSerializedAutoSave';

export type { AutoSaveStatus };

interface AutoSaveIndicatorProps {
  status: AutoSaveStatus;
  t: (path: string) => string;
  onRetry?: () => void;
}

const SAVED_STATUS_VISIBILITY_MS = 1800;

/** Keep active save states visible and retire a successful result after it has been acknowledged. */
export function AutoSaveIndicator({ status, t, onRetry }: AutoSaveIndicatorProps) {
  const [showSavedStatus, setShowSavedStatus] = useState(status === 'saved');

  useEffect(() => {
    if (status !== 'saved') {
      setShowSavedStatus(false);
      return;
    }

    setShowSavedStatus(true);
    const timer = window.setTimeout(() => setShowSavedStatus(false), SAVED_STATUS_VISIBILITY_MS);
    return () => window.clearTimeout(timer);
  }, [status]);

  if (status === 'idle' || (status === 'saved' && !showSavedStatus)) return null;

  const icon = status === 'saving'
    ? <LoaderCircle size={15} className="is-spinning" />
    : status === 'error' || status === 'invalid'
      ? <CircleAlert size={15} />
      : status === 'saved'
        ? <Check size={15} />
        : <Clock size={15} />;

  return (
    <span className={`auto-save-status is-${status}`} role="status" aria-live="polite">
      {icon}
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
