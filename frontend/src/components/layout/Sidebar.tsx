import { Moon, Sun, StickyNote, BookOpen, Bot, CalendarClock, MousePointerClick, ChartColumn, Check, CircleDashed, Globe, ListTodo, Settings, Users, Wrench, MoreHorizontal, PanelLeftClose, PanelLeftOpen, Search, MessageCircle, ArrowUpRight } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';

import type { AppSettings, TaskWorkspaceView, AvatarIcon, NavKey, SettingsSection } from '../../types';
import { useI18n } from '../../i18n';
import { settingsNavigation } from './settingsNavigation';
import { AvatarBadge } from '../AvatarPicker';
import { AvatarPopover, Button, Dialog, IconButton, useFeedback } from '../ui';
import { userErrorMessage } from '../../utils/userError';

interface SidebarProps {
  activeNav: NavKey;
  conversationTab?: 'chat' | 'groups';
  chatUnreadCount?: number;
  groupUnreadCount?: number;
  settings: AppSettings;
  onOpenSettings?: (section: SettingsSection) => void;
  onNavChange: (nav: NavKey, taskView?: TaskWorkspaceView) => void;
  onSettingsSave: (settings: AppSettings) => Promise<AppSettings>;
  contextCollapsed?: boolean;
  onToggleContext?: () => void;
}

export function Sidebar({ activeNav, conversationTab = 'chat', chatUnreadCount = 0, groupUnreadCount = 0, settings, onNavChange, onOpenSettings, onSettingsSave, contextCollapsed, onToggleContext }: SidebarProps) {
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

  const activePage = activeNav === 'groups' || activeNav === 'chat' ? 'sessions' : activeNav;
  const primaryNav = [
    { key: 'sessions', icon: MessageCircle, unread: chatUnreadCount + groupUnreadCount },
    { key: 'tasks', icon: ListTodo, unread: 0 },
  ] as const;
  const secondaryNav = [
    { key: 'agents', icon: Bot },
    { key: 'tools', icon: Wrench },
    { key: 'skills', icon: BookOpen },
    { key: 'monitor', icon: ChartColumn },
    { key: 'settings', icon: Settings },
  ] as const;

  function openPage(key: typeof primaryNav[number]['key'] | typeof secondaryNav[number]['key']) {
    onNavChange(key === 'sessions' ? conversationTab : key);
  }

  const term = query.trim().toLowerCase();
  // Keep the unfiltered list identical to the rail. Subviews are searchable shortcuts.
  const matches = jumpOpen ? [
    ...[...primaryNav, ...secondaryNav].map(({ key, icon }) => ({
      key, icon, label: t(`nav.${key}`), keywords: key === 'tasks' ? 'tasks' : key, run: () => openPage(key),
    })),
    ...(term ? [
      { key: 'chat', icon: MessageCircle, label: t('nav.chat'), keywords: 'chat 聊天 单聊 direct', run: () => onNavChange('chat') },
      { key: 'groups', icon: Users, label: t('nav.groups'), keywords: 'groups 群聊 group chats', run: () => onNavChange('groups') },
      { key: 'notes', icon: StickyNote, label: t('quickNotes.title'), keywords: 'notes memo sticky 随手记 便签 备忘录', run: () => onNavChange('tasks', 'notes') },
      { key: 'scheduled', icon: CalendarClock, label: t('tasks.kind.scheduled'), keywords: 'scheduling scheduled tasks cron heartbeat 定时任务 心跳 自动执行', run: () => onNavChange('tasks', 'scheduled') },
      { key: 'manual', icon: MousePointerClick, label: t('tasks.kind.manual'), keywords: 'manual script 脚本 手动执行', run: () => onNavChange('tasks', 'manual') },
      { key: 'todo', icon: ListTodo, label: t('tasks.kind.todo'), keywords: 'todo check 待办事项', run: () => onNavChange('tasks', 'todo') },
      { key: 'inbox', icon: CircleDashed, label: t('tasks.viewInbox'), keywords: 'inbox unfinished 未完成', run: () => onNavChange('tasks', 'inbox') },
      { key: 'done', icon: Check, label: t('tasks.viewDone'), keywords: 'done completed 已完成', run: () => onNavChange('tasks', 'done') },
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
            active={activePage === key}
            onClick={() => openPage(key)}
            icon={<Icon size={20} />}
            label={t(`nav.${key}`)}
            showUnread={unread > 0}
          />
        ))}
        <span className="rail-group-label">{t('workspace.manage')}</span>
        {secondaryNav.map(({ key, icon: Icon }) => <NavButton key={key} className="desktop-nav-item" active={activePage === key} onClick={() => openPage(key)} icon={<Icon size={21} />} label={t(`nav.${key}`)} />)}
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
            <button key={key} type="button" onClick={() => jump(run)} aria-current={activePage === key ? 'page' : undefined}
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
