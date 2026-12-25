import { ChevronDown, LoaderCircle } from 'lucide-react';
import { useI18n } from '../i18n';
import { IconButton } from './ui';

interface OlderExecutionsProps {
  hasMore: boolean;
  loadingMore: boolean;
  moreFailed: boolean;
  loadMore: () => void;
}

export function OlderExecutions({ hasMore, loadingMore, moreFailed, loadMore }: OlderExecutionsProps) {
  const { t } = useI18n();
  if (!hasMore) return null;
  return <div className="execution-history-more">
    {moreFailed && <span role="alert">{t('tasks.detail.olderRunsFailed')}</span>}
    <IconButton label={t(moreFailed ? 'common.retry' : 'tasks.detail.olderRuns')}
      disabled={loadingMore} aria-busy={loadingMore} onClick={loadMore}>
      {loadingMore ? <LoaderCircle size={18} className="is-spinning" /> : <ChevronDown size={18} />}
    </IconButton>
  </div>;
}
