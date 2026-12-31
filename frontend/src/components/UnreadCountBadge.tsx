import { useI18n } from '../i18n';

export function UnreadCountBadge({ count = 0 }: { count?: number }) {
  const { t } = useI18n();
  if (count <= 0) return null;
  const label = t('conversation.unreadCount', { count });
  return (
    <span className="unread-count-badge" aria-label={label} title={label}>
      {count > 99 ? '99+' : count}
    </span>
  );
}
