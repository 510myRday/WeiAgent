import { Moon, Sun, NotebookPen, BookOpen, Bot, CalendarClock, MousePointerClick, ChartColumn, Globe, ListChecks, Settings, Users, Wrench, MoreHorizontal, PanelLeftClose, PanelLeftOpen, Search, MessageCircle, ArrowUpRight } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';

import type { AppSettings, TaskWorkspaceView, AvatarIcon, NavKey, SettingsSection } from '../../types';
import { useI18n } from '../../i18n';
import { settingsNavigation } from './settingsNavigation';
import { AvatarBadge } from '../AvatarPicker';
import { UnreadCountBadge } from '../UnreadCountBadge';
import { AvatarPopover, Button, Dialog, IconButton, useFeedback } from '../ui';
import { userErrorMessage } from '../../utils/userError';

interface SidebarProps {
  activeNav: NavKey;
  chatUnreadCount?: number;
  groupUnreadCount?: number;
  settings: AppSettings;
  onOpenSettings?: (section: SettingsSection) => void;
  onNavChange: (nav: NavKey, taskView?: TaskWorkspaceView) => void;
  onSettingsSave: (settings: AppSettings) => Promise<AppSettings>;
  contextCollapsed?: boolean;
  onToggleContext?: () => void;
}

export function Sidebar({ activeNav, chatUnreadCount = 0, groupUnreadCount = 0, settings, onNavChange, onOpenSettings, onSettingsSave, contextCollapsed, onToggleContext }: SidebarProps) {
  const { t, locale, setLocale } = useI18n();
  const { toast } = useFeedback();
  const [light, setLight] = useState(() => document.documentElement.dataset.theme === 'light');
  function switchTheme() {
    const theme = light ? 'dark' : 'light';
    document.documentElement.dataset.theme = theme;
    setLight(!light);
    try { localStorage.setItem('weiagent-theme', theme); } catch { /* Keep the in-memory choice. */ }
  }
  const themeLabel = t(light ? 'workspace.themeDark' : 'workspace.themeLight');
  const ThemeIcon = light ? Moon : Sun;
  const [jumpOpen, setJumpOpen] = useState(false);
  const [query, setQuery] = useState('');
  const search = useRef<HTMLInputElement>(null);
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

  useEffect(() => {
    function openJump(event: KeyboardEvent) {
      if (!(event.ctrlKey || event.metaKey) || event.key !== '/' || event.repeat) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      event.preventDefault();
      setJumpOpen(true);
    }
    window.addEventListener('keydown', openJump);
    return () => window.removeEventListener('keydown', openJump);
  }, []);

  useEffect(() => {
    if (jumpOpen) search.current?.focus();
    else setQuery('');
  }, [jumpOpen]);

  const primaryNav = [
    { key: 'chat', icon: MessageCircle, unread: chatUnreadCount },
    { key: 'groups', icon: Users, unread: groupUnreadCount },
    { key: 'memos', icon: NotebookPen, unread: 0 },
    { key: 'tasks', icon: ListChecks, unread: 0 },
  ] as const;
  const secondaryNav = [
    { key: 'agents', icon: Bot },
    { key: 'tools', icon: Wrench },
    { key: 'skills', icon: BookOpen },
    { key: 'monitor', icon: ChartColumn },
    { key: 'settings', icon: Settings },
  ] as const;

  const keywords: Partial<Record<NavKey, string>> = {
    chat: 'chat chats sessions direct 会话 聊天 单聊',
    groups: 'groups group chats sessions 会话 聊天 群聊',
    memos: 'memos notes sticky todo 随手记 便签 备忘录 待办事项 笔记',
  };
  const term = query.trim().toLowerCase();
  // Keep the unfiltered list identical to the rail. Subviews are searchable shortcuts.
  const matches = jumpOpen ? [
    ...[...primaryNav, ...secondaryNav].map(({ key, icon }) => ({
      key, icon, label: t(`nav.${key}`), keywords: keywords[key] ?? key, run: () => onNavChange(key),
    })),
    ...(term ? [
      { key: 'scheduled', icon: CalendarClock, label: t('quickNotes.scheduled'), keywords: 'scheduling scheduled tasks automatic cron heartbeat 定时任务 心跳 自动执行', run: () => onNavChange('tasks', 'scheduled') },
      { key: 'manual', icon: MousePointerClick, label: t('quickNotes.manual'), keywords: 'manual tasks script 脚本 手动任务 手动执行', run: () => onNavChange('tasks', 'manual') },
    ] : []),
    ...(term && onOpenSettings ? settingsNavigation.map(({ key, icon, title, description }) => ({
      key, icon, label: t(title),
      keywords: `${key} ${t(description)} ${key === 'providers' ? 'API LLM' : ''}`,
      run: () => onOpenSettings(key),
    })) : []),
  ].filter(({ label, keywords }) => `${label} ${keywords}`.toLowerCase().includes(term)) : [];

  function jump(run: () => void) {
    setJumpOpen(false);
    run();
  }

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
          trigger={() => (
            <button className="rail-avatar-button" type="button" title={t('workspace.myAvatar')} aria-label={t('workspace.myAvatar')}>
              <AvatarBadge icon={settings.avatar_icon} color={settings.avatar_color} size={22} className="avatar-badge avatar-badge-rail" />
            </button>
          )}
        />
        <strong>{t('brand.name')}</strong>
      </div>
      <button className="rail-search" type="button" title={t('workspace.jump')} aria-label={t('workspace.jump')} aria-keyshortcuts="Control+/ Meta+/" onClick={() => setJumpOpen(true)}>
        <Search size={17} /><span>{t('workspace.jump')}</span><kbd>{/Mac/.test(navigator.platform) ? '⌘' : 'Ctrl'} /</kbd>
      </button>
      <nav className="sidebar-nav">
        <span className="rail-group-label">{t('workspace.work')}</span>
        {primaryNav.map(({ key, icon: Icon, unread }) => (
          <NavButton
            key={key}
            active={activeNav === key}
            onClick={() => onNavChange(key)}
            icon={<Icon size={20} />}
            label={t(`nav.${key}`)}
            unreadCount={unread}
          />
        ))}
        <span className="rail-group-label">{t('workspace.manage')}</span>
        {secondaryNav.map(({ key, icon: Icon }) => <NavButton key={key} className="desktop-nav-item" active={activeNav === key} onClick={() => onNavChange(key)} icon={<Icon size={21} />} label={t(`nav.${key}`)} />)}
        <NavButton className="mobile-more-button" active={secondaryNav.some(({ key }) => key === activeNav)} onClick={() => setMoreOpen(true)} icon={<MoreHorizontal size={21} />} label={t('ux.more')} />
      </nav>

      <div className="sidebar-footer">
        <IconButton variant="rail" label={themeLabel} onClick={switchTheme}>
          <ThemeIcon size={18} />
          <span>{t(light ? 'workspace.shortDark' : 'workspace.shortLight')}</span>
        </IconButton>
        <IconButton
          disabled={localeSaving}
          variant="rail"
          type="button"
          onClick={() => void handleLocaleToggle()}
          label={locale === 'zh' ? t('lang.switchTo') : t('lang.switchToZh')}
        >
          <Globe size={18} />
          <span>{locale === 'zh' ? 'EN' : '中'}</span>
        </IconButton>
        {onToggleContext ? (
          <IconButton
            variant="rail"
            label={t(contextCollapsed ? 'ux.showList' : 'ux.hideList')}
            aria-expanded={!contextCollapsed}
            onClick={onToggleContext}
          >
            {contextCollapsed ? <PanelLeftOpen size={18} /> : <PanelLeftClose size={18} />}
            <span>{t(contextCollapsed ? 'workspace.shortShowList' : 'workspace.shortHideList')}</span>
          </IconButton>
        ) : null}
      </div>
      <Dialog open={jumpOpen} title={t('workspace.jump')} closeLabel={t('common.close')} onClose={() => setJumpOpen(false)} size="sm">
        <input
          type="search"
          ref={search}
          value={query}
          placeholder={t('workspace.findPage')}
          aria-label={t('workspace.findPage')}
          onChange={(event) => setQuery(event.target.value)}
          onKeyDown={(event) => {
            if (event.nativeEvent.isComposing || !matches.length) return;
            if (event.key === 'Enter') {
              // Dialog cleanup restores focus to the trigger before the browser activates Enter.
              event.preventDefault();
              jump(matches[0].run);
            } else if (event.key === 'ArrowDown') {
              event.preventDefault();
              event.currentTarget.parentElement?.querySelector<HTMLButtonElement>('.jump-list button')?.focus();
            }
          }}
        />
        <div className="jump-list">
          {matches.map(({ key, icon: Icon, label, run }) => (
            <button key={key} type="button" onClick={() => jump(run)} aria-current={activeNav === key ? 'page' : undefined}
              onKeyDown={(event) => {
                const row = event.currentTarget;
                if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
                  event.preventDefault();
                  const next = event.key === 'ArrowDown' ? row.nextElementSibling : row.previousElementSibling;
                  (next instanceof HTMLElement ? next : search.current)?.focus();
                }
              }}
            >
              <Icon size={18} />{label}<ArrowUpRight size={16} />
            </button>
          ))}
          {!matches.length && <p role="status">{t('ux.noMatches')}</p>}
        </div>
      </Dialog>
      <Dialog open={moreOpen} title={t('ux.more')} closeLabel={t('common.close')} onClose={() => setMoreOpen(false)} size="sm">
        <nav className="mobile-more-grid" aria-label={t('sidebar.ariaLabel')}>
          {secondaryNav.map(({ key, icon: Icon }) => <button key={key} type="button" aria-current={activeNav === key ? 'page' : undefined} onClick={() => { setMoreOpen(false); onNavChange(key); }}><Icon size={21} /><span>{t(`nav.${key}`)}</span></button>)}
        </nav>
        <div className="mobile-preferences">
          <Button icon={<ThemeIcon size={17} />} onClick={switchTheme}>{themeLabel}</Button>
          <AvatarPopover icon={settings.avatar_icon} color={settings.avatar_color} title={t('sidebar.avatarPreview')} pickerTitle={t('agentConfig.avatarChange')} colorLabel={t('agentConfig.avatarColor')} onChange={handleAvatarChange} trigger={() => <button type="button" className="button button-secondary">{t('agentConfig.avatarChange')}</button>} />
          <button type="button" className="button button-secondary" disabled={localeSaving} onClick={() => void handleLocaleToggle()}><Globe size={17} />{locale === 'zh' ? 'English' : '中文'}</button>
        </div>
      </Dialog>
    </aside>
  );
}

function NavButton({
  active,
  className,
  onClick,
  icon,
  label,
  unreadCount = 0,
}: {
  active: boolean;
  className?: string;
  onClick: () => void;
  icon: ReactNode;
  label: string;
  unreadCount?: number;
}) {
  const { t } = useI18n();
  return (
    <IconButton className={className} variant="rail" active={active} type="button" onClick={onClick} label={label}
      aria-current={active ? 'page' : undefined}
      aria-description={unreadCount > 0 ? t('conversation.unreadCount', { count: unreadCount }) : undefined}>
      {icon}
      <span className="rail-nav-label">{label}</span>
      <UnreadCountBadge count={unreadCount} />
    </IconButton>
  );
}
