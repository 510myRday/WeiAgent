import { BookOpen, Bot, CalendarClock, ChartColumn, Globe, ListTodo, Settings, Users, Wrench, MoreHorizontal, PanelLeftClose, PanelLeftOpen } from 'lucide-react';
import { useState, type ReactNode } from 'react';

import type { AppSettings, AvatarIcon, NavKey } from '../../types';
import { useI18n } from '../../i18n';
import { AvatarBadge } from '../AvatarPicker';
import { AvatarPopover, Dialog, IconButton, useFeedback } from '../ui';
import { userErrorMessage } from '../../utils/userError';

interface SidebarProps {
  activeNav: NavKey;
  chatUnreadCount?: number;
  groupUnreadCount?: number;
  taskCount?: number;
  settings: AppSettings;
  onNavChange: (nav: NavKey) => void;
  onSettingsSave: (settings: AppSettings) => Promise<AppSettings>;
  contextCollapsed?: boolean;
  onToggleContext?: () => void;
}

export function Sidebar({ activeNav, chatUnreadCount = 0, groupUnreadCount = 0, taskCount = 0, settings, onNavChange, onSettingsSave, contextCollapsed, onToggleContext }: SidebarProps) {
  const { t, locale, setLocale } = useI18n();
  const { toast } = useFeedback();
  const [moreOpen, setMoreOpen] = useState(false);
  const [localeSaving, setLocaleSaving] = useState(false);

  function handleAvatarChange(next: { icon: AvatarIcon; color: string }) {
    void onSettingsSave({ ...settings, avatar_icon: next.icon, avatar_color: next.color })
      .catch((cause) => toast.error(userErrorMessage(cause, {
        summary: t('error.settingsSaveFailed'),
        recovery: t('error.retryConnection'),
      })));
  }

  async function handleLocaleToggle() {
    if (localeSaving) return;
    setLocaleSaving(true);
    const previousLocale = locale;
    const nextLocale = locale === 'zh' ? 'en' : 'zh';
    setLocale(nextLocale);
    try {
      const updated = await onSettingsSave({ ...settings, language: nextLocale });
      setLocale(updated.language);
    } catch (cause) {
      setLocale(previousLocale);
      toast.error(userErrorMessage(cause, {
        summary: t('error.settingsSaveFailed'),
        recovery: t('error.retryConnection'),
      }));
    } finally {
      setLocaleSaving(false);
    }
  }

  const secondaryNav = [
    { key: 'agents' as const, icon: Bot },
    { key: 'tools' as const, icon: Wrench },
    { key: 'skills' as const, icon: BookOpen },
    { key: 'monitor' as const, icon: ChartColumn },
    { key: 'settings' as const, icon: Settings },
  ];

  return (
    <aside className="sidebar app-rail" aria-label={t('sidebar.ariaLabel')}>
      <div className="rail-header">
        <AvatarPopover
          icon={settings.avatar_icon}
          color={settings.avatar_color}
          title={t('sidebar.avatarPreview')}
          pickerTitle={t('agentConfig.avatarChange')}
          colorLabel={t('agentConfig.avatarColor')}
          onChange={handleAvatarChange}
          className="rail-avatar-popover"
          trigger={() => (
            <button className="rail-avatar-button" type="button" title={t('brand.name')} aria-label={t('brand.name')}>
              <AvatarBadge icon={settings.avatar_icon} color={settings.avatar_color} size={22} className="avatar-badge avatar-badge-rail" />
            </button>
          )}
        />
        <div className="rail-brand-copy" aria-hidden="true">
          <strong>{t('brand.name')}</strong>
          <span>{t('brand.tagline')}</span>
        </div>
      </div>

      <nav className="sidebar-nav">
        <NavButton
          active={activeNav === 'chat'}
          onClick={() => onNavChange('chat')}
          icon={<ChatBubbleMoreIcon />}
          label={t('nav.chat')}
          showUnread={chatUnreadCount > 0}
        />
        <NavButton
          active={activeNav === 'groups'}
          onClick={() => onNavChange('groups')}
          icon={<Users size={21} />}
          label={t('nav.groups')}
          showUnread={groupUnreadCount > 0}
        />
        <NavButton active={activeNav === 'tasks'} onClick={() => onNavChange('tasks')} icon={<ListTodo size={21} />} label={t('nav.tasks')} showUnread={activeNav !== 'tasks' && taskCount > 0} />
        <NavButton active={activeNav === 'scheduling'} onClick={() => onNavChange('scheduling')} icon={<CalendarClock size={21} />} label={t('nav.scheduling')} />
        {secondaryNav.map(({ key, icon: Icon }) => <NavButton key={key} className="desktop-nav-item" active={activeNav === key} onClick={() => onNavChange(key)} icon={<Icon size={21} />} label={t(`nav.${key}`)} />)}
        <NavButton className="mobile-more-button" active={secondaryNav.some(({ key }) => key === activeNav)} onClick={() => setMoreOpen(true)} icon={<MoreHorizontal size={21} />} label={t('ux.more')} />
      </nav>

      <div className="sidebar-spacer" />
      <div className="sidebar-footer">
        {onToggleContext ? <IconButton variant="rail" label={t(contextCollapsed ? 'ux.showList' : 'ux.hideList')} aria-expanded={!contextCollapsed} onClick={onToggleContext}>{contextCollapsed ? <PanelLeftOpen size={20} /> : <PanelLeftClose size={20} />}</IconButton> : null}
        <IconButton
          className="lang-switch"
          disabled={localeSaving}
          variant="rail"
          type="button"
          onClick={() => void handleLocaleToggle()}
          label={locale === 'zh' ? t('lang.switchTo') : t('lang.switchToZh')}
        >
          <Globe size={17} />
          <span>{locale === 'zh' ? 'EN' : '中'}</span>
        </IconButton>
      </div>
      <Dialog open={moreOpen} title={t('ux.more')} closeLabel={t('common.close')} onClose={() => setMoreOpen(false)} size="sm">
        <nav className="mobile-more-grid" aria-label={t('sidebar.ariaLabel')}>
          {secondaryNav.map(({ key, icon: Icon }) => <button key={key} type="button" aria-current={activeNav === key ? 'page' : undefined} onClick={() => { setMoreOpen(false); onNavChange(key); }}><Icon size={21} /><span>{t(`nav.${key}`)}</span></button>)}
        </nav>
        <div className="mobile-preferences">
          <AvatarPopover icon={settings.avatar_icon} color={settings.avatar_color} title={t('sidebar.avatarPreview')} pickerTitle={t('agentConfig.avatarChange')} colorLabel={t('agentConfig.avatarColor')} onChange={handleAvatarChange} trigger={() => <button type="button" className="button button-secondary">{t('agentConfig.avatarChange')}</button>} />
          <button type="button" className="button button-secondary" disabled={localeSaving} onClick={() => void handleLocaleToggle()}><Globe size={17} />{locale === 'zh' ? 'English' : '中文'}</button>
        </div>
      </Dialog>
    </aside>
  );
}

function ChatBubbleMoreIcon() {
  return (
    <svg width="21" height="21" viewBox="0 0 24 24" fill="none" aria-hidden="true" focusable="false">
      <path
        d="M8.9 18.3 5.2 20l.7-3.1C3.5 15.5 2 13.4 2 10.8 2 6.5 6.3 3.5 12 3.5s10 3 10 7.3-4.3 8-10 8c-1.1 0-2.1-.2-3.1-.5Z"
        stroke="currentColor"
        strokeWidth="2"
        strokeLinecap="round"
        strokeLinejoin="round"
      />
      <circle cx="8" cy="10.8" r="1" fill="currentColor" />
      <circle cx="12" cy="10.8" r="1" fill="currentColor" />
      <circle cx="16" cy="10.8" r="1" fill="currentColor" />
    </svg>
  );
}

function NavButton({
  active,
  className,
  onClick,
  icon,
  label,
  showUnread = false,
}: {
  active: boolean;
  className?: string;
  onClick: () => void;
  icon: ReactNode;
  label: string;
  showUnread?: boolean;
}) {
  return (
    <IconButton className={className} variant="rail" active={active} type="button" onClick={onClick} label={label} aria-current={active ? 'page' : undefined}>
      {icon}
      {showUnread ? <span className="nav-unread-dot" aria-label={label} title={label} /> : null}
      <span className="rail-nav-label">{label}</span>
    </IconButton>
  );
}
