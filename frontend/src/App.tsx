import { countUnreadConversations, readUnreadConversations } from './hooks/conversationStorage';
import { lazy, Suspense, useCallback, useMemo, useRef, useState, useEffect } from 'react';
import { RefreshCw } from 'lucide-react';
import type { AppSettings, TaskWorkspaceView, MobileView, NavKey, SettingsSection } from './types';
import { useSettings, useProviders, useAgents, useAgentActivity } from './hooks';
import { WorkspaceNavigationContext } from './components/layout/WorkspaceNavigation';
import { Sidebar } from './components/layout';
import { AppErrorBoundary } from './components/AppErrorBoundary';
import { ChatPanel } from './features/chat/ChatPanel';
import { Button, useFeedback } from './components/ui';
import { isLocale, useI18n } from './i18n';
import { userErrorMessage } from './utils/userError';
import { sortAgentsByRecentConversation } from './utils/agentSorting';
import { readWorkspaceRoute, useWorkspaceHistory, type WorkspaceRoute } from './hooks/useWorkspaceHistory';
import { useSessionState } from './hooks/useSessionState';
import { ViewActivityContext } from './hooks/useViewActivity';
import { useWorkspaceScroll } from './hooks/useWorkspaceScroll';
import {
  readPersistedActiveAgentId,
  readPersistedActiveNav,
  readPersistedTaskView,
  resolveTaskRoute,
  taskPageForView,
  readPersistedMobileView,
  writePersistedActiveNav,
  writePersistedMobileView,
} from './utils/navigationState';

const AgentsPanel = lazy(() => import('./features/agents/AgentsPanel').then((module) => ({ default: module.AgentsPanel })));
const ToolsPanel = lazy(() => import('./features/tools/ToolsPanel').then((module) => ({ default: module.ToolsPanel })));
const SkillsPanel = lazy(() => import('./features/tools/SkillsPanel').then((module) => ({ default: module.SkillsPanel })));
const SettingsPanel = lazy(() => import('./features/settings/SettingsPanel').then((module) => ({ default: module.SettingsPanel })));
const MonitorPanel = lazy(() => import('./features/monitor/MonitorPanel').then((module) => ({ default: module.MonitorPanel })));
const MemosPanel = lazy(() => import('./features/tasks/TasksPanel').then((module) => ({ default: module.MemosPanel })));
const TasksPanel = lazy(() => import('./features/tasks/TasksPanel').then((module) => ({ default: module.TasksPanel })));


function defaultTaskView(nav: NavKey) {
  return nav === 'memos' ? 'notes' : 'manual';
}

export function App() {
  const { t, locale, setLocale } = useI18n();
  const [initialRoute] = useState(readWorkspaceRoute);
  const { toast } = useFeedback();
  const [activeNav, setActiveNav] = useState<NavKey>(() => initialRoute.nav ?? readPersistedActiveNav());
  const TaskPage = activeNav === 'memos' ? MemosPanel : activeNav === 'tasks' ? TasksPanel : null;
  const [settingsSection, setSettingsSection] = useState<SettingsSection>(() => initialRoute.section ?? 'runtime');
  const [returnRoutes, setReturnRoutes] = useSessionState<WorkspaceRoute[]>('return-routes', []);
  const [contextCollapsed, setContextCollapsed] = useSessionState('context-collapsed', false);
  const [isDesktop, setIsDesktop] = useState(() => window.matchMedia('(min-width: 921px)').matches);
  const [mobileView, setMobileView] = useState<MobileView>(() => (
    initialRoute.view ?? (TaskPage ? 'main' : (isDesktop ? 'list' : readPersistedMobileView()))
  ));
  const [pendingConversationId, setPendingConversationId] = useState('');
  const [pendingGroupId, setPendingGroupId] = useState('');
  const [initialUnread] = useState(() => countUnreadConversations(readUnreadConversations()));
  const [chatUnreadCount, setChatUnreadCount] = useState(initialUnread.chat);
  const [groupUnreadCount, setGroupUnreadCount] = useState(initialUnread.groups);
  const [taskView, setTaskView] = useState<TaskWorkspaceView>(() => {
    if (initialRoute.nav) return initialRoute.taskView ?? defaultTaskView(activeNav);
    return readPersistedTaskView() ?? defaultTaskView(activeNav);
  });
  const [taskPageKey, setTaskPageKey] = useState(0);
  const [initialLoadError, setInitialLoadError] = useState('');
  const [isRefreshingInitialData, setIsRefreshingInitialData] = useState(false);
  const hasRestoredInitialChatSelectionRef = useRef(false);
  const hasUserSelectedAgentRef = useRef(false);
  const [persistedInitialAgentId] = useState(readPersistedActiveAgentId);
  const persistedActiveAgentIdRef = useRef(persistedInitialAgentId);

  useEffect(() => { writePersistedActiveNav(activeNav); }, [activeNav]);
  useEffect(() => { writePersistedMobileView(mobileView); }, [mobileView]);

  useEffect(() => {
    const desktopQuery = window.matchMedia('(min-width: 921px)');
    const syncResponsiveState = () => {
      setIsDesktop(desktopQuery.matches);
      if (desktopQuery.matches) {
        setMobileView(activeNav === 'tasks' || activeNav === 'memos' ? 'main' : 'list');
      }
    };
    syncResponsiveState();
    desktopQuery.addEventListener('change', syncResponsiveState);
    return () => {
      desktopQuery.removeEventListener('change', syncResponsiveState);
    };
  }, [activeNav]);

  const {
    settingsForm,
    setSettingsForm,
    refreshSettings,
    saveSettings,
  } = useSettings();
  const {
    providers,
    activeProviderId,
    setActiveProviderId,
    refreshProviders,
    addProvider,
    editProvider,
    removeProvider,
  } = useProviders();
  const {
    agents,
    activeAgentId,
    setActiveAgentId,
    isLoadingAgents,
    refreshAgents,
    addAgent,
    editAgent,
    editAgentProfile,
    removeAgent,
  } = useAgents();
  const agentIds = useMemo(() => agents.map((agent) => agent.id), [agents]);
  const route = {
    nav: activeNav, section: settingsSection, view: mobileView, agentId: activeAgentId,
    taskView: TaskPage ? taskView : undefined,
  };
  function openTaskPage(view: TaskWorkspaceView) {
    setTaskView(view);
    setTaskPageKey(key => key + 1);
  }
  function restoreRoute(next: Partial<WorkspaceRoute>) {
    const taskRoute = resolveTaskRoute(next.nav, next.taskView);
    if (taskRoute) {
      if (taskRoute.taskView !== taskView) openTaskPage(taskRoute.taskView);
      setActiveNav(taskRoute.nav);
    } else if (next.nav) setActiveNav(next.nav);
    if (next.section) setSettingsSection(next.section);
    if (next.view) setMobileView(next.view);
    if (next.agentId !== undefined) {
      hasUserSelectedAgentRef.current = true;
      setActiveAgentId(next.agentId);
    }
  }
  useWorkspaceHistory(route, restoreRoute);
  useWorkspaceScroll(`${activeNav}:${settingsSection}:${activeAgentId}`);
  useEffect(() => {
    const initial = initialRoute;
    if (initial.agentId !== undefined) {
      hasUserSelectedAgentRef.current = true;
      setActiveAgentId(initial.agentId);
    }
  }, [initialRoute, setActiveAgentId]);

  function rememberOrigin() {
    setReturnRoutes((current) => [...current.filter((item) => !sameDestination(item, route)), route].slice(-8));
  }
  const returnRouteIndex = returnRoutes.reduce((last, item, index) => sameDestination(item, route) ? last : index, -1);
  const returnRoute = returnRoutes[returnRouteIndex];

  function returnToOrigin() {
    const previous = returnRoute;
    if (!previous) return;
    restoreRoute(previous);
    setReturnRoutes((current) => current.slice(0, returnRouteIndex));
  }
  // Keep the unread index alive on every route. Defer selecting a chat and
  // fetching its transcript until the first visit, then preserve drafts and streams.
  const chatMode = activeNav === 'groups' ? 'groups' : activeNav === 'chat' ? 'agents' : null;
  const [lastChatMode, setLastChatMode] = useState<typeof chatMode>(chatMode);
  useEffect(() => { if (chatMode) setLastChatMode(chatMode); }, [chatMode]);
  const mountedChatMode = chatMode ?? lastChatMode;
  const chatVisible = chatMode !== null;
  const {
    applySnapshot,
    latestConversationUpdatedAtByAgent,
    isReady: isAgentActivityReady,
    touchAgentActivity,
  } = useAgentActivity(agentIds);

  const handleAgentChange = useCallback((id: string) => {
    hasUserSelectedAgentRef.current = true;
    setActiveAgentId(id);
  }, [setActiveAgentId]);

  useEffect(() => {
    if (
      hasRestoredInitialChatSelectionRef.current
      || hasUserSelectedAgentRef.current
      || !isAgentActivityReady
      || agents.length === 0
    ) return;

    const persistedAgentExists = persistedActiveAgentIdRef.current
      && agents.some((agent) => agent.id === persistedActiveAgentIdRef.current);
    if (persistedAgentExists) {
      hasRestoredInitialChatSelectionRef.current = true;
      return;
    }

    const preferredAgent = sortAgentsByRecentConversation(
      agents,
      latestConversationUpdatedAtByAgent,
    )[0];
    if (preferredAgent) setActiveAgentId(preferredAgent.id);
    hasRestoredInitialChatSelectionRef.current = true;
  }, [agents, isAgentActivityReady, latestConversationUpdatedAtByAgent, setActiveAgentId]);

  const initialized = useRef(false);
  const refreshAll = useCallback(async () => {
    setIsRefreshingInitialData(true);
    setInitialLoadError('');
    const [settingsResult, providersResult, agentsResult] = await Promise.allSettled([
      refreshSettings(),
      refreshProviders(),
      refreshAgents(),
    ]);
    if (settingsResult.status === 'fulfilled' && isLocale(settingsResult.value.language)) {
      setLocale(settingsResult.value.language);
    }
    const initialResults: Array<[string, PromiseSettledResult<unknown>]> = [
      ['settings', settingsResult],
      ['providers', providersResult],
      ['agents', agentsResult],
    ];
    const errors = initialResults
      .filter((entry): entry is [string, PromiseRejectedResult] => entry[1].status === 'rejected')
      .map(([name, result]) => {
        const detail = result.reason instanceof Error ? result.reason.message.trim() : '';
        return detail ? `${name}: ${detail}` : `${name}: ${t('error.unknown')}`;
      });
    if (errors.length > 0) {
      const message = userErrorMessage(new Error(errors.join(' ')), {
        summary: t('error.initialLoadFailed'),
        recovery: t('error.retryConnection'),
      });
      setInitialLoadError(message);
      toast.error(message);
    }
    setIsRefreshingInitialData(false);
  }, [refreshAgents, refreshProviders, refreshSettings, setLocale, t, toast]);

  async function saveSettingsWithLocale(payload: AppSettings) {
    const next = { ...payload, language: isLocale(payload.language) ? payload.language : locale };
    const updated = await saveSettings(next);
    if (isLocale(updated.language)) {
      setLocale(updated.language);
    }
    return updated;
  }

  function handleNavChange(nav: NavKey, view?: TaskWorkspaceView) {
    if (nav === 'tasks' || nav === 'memos') openTaskPage(view ?? defaultTaskView(nav));
    if (nav !== activeNav) setContextCollapsed(false);
    setReturnRoutes([]);
    setActiveNav(nav);
    setMobileView(nav === 'tasks' || nav === 'memos' ? 'main' : 'list');
  }

  function openSettings(section: SettingsSection) {
    rememberOrigin();
    setSettingsSection(section);
    setActiveNav('settings');
    setMobileView('main');
  }

  useEffect(() => {
    // Language changes also recreate t and refreshAll. Refetching here used
    // to race the language write and reset unsaved settings.
    if (initialized.current) return;
    initialized.current = true;
    void refreshAll();
  }, [refreshAll]);

  function openAgentSettings(id: string) {
    rememberOrigin();
    hasUserSelectedAgentRef.current = true;
    setActiveAgentId(id);
    setActiveNav('agents');
    setMobileView('main');
  }

  function openMainPane() {
    setMobileView('main');
  }

  function openListPane() {
    setContextCollapsed(false);
    setMobileView('list');
  }

  function openTasks(view: TaskWorkspaceView = 'manual') {
    handleNavChange(taskPageForView(view), view);
  }

  function openConversation(scopeId: string, conversationId: string) {
    hasUserSelectedAgentRef.current = true;
    if (scopeId.startsWith('group:')) {
      setPendingGroupId(scopeId.slice('group:'.length));
      setActiveNav('groups');
    } else {
      setPendingGroupId('');
      setActiveAgentId(scopeId);
      setActiveNav('chat');
    }
    setPendingConversationId(conversationId);
    setMobileView('main');
  }

  useEffect(() => {
    const openSettingsShortcut = (event: globalThis.KeyboardEvent) => {
      if (
        !(event.ctrlKey || event.metaKey)
        || event.key !== ','
        || document.querySelector('[role="dialog"]')
      ) {
        return;
      }
      event.preventDefault();
      setActiveNav('settings');
      setSettingsSection('runtime');
      setMobileView('list');
    };
    window.addEventListener('keydown', openSettingsShortcut);
    return () => window.removeEventListener('keydown', openSettingsShortcut);
  }, []);

  return (
    <main className={`workspace-shell mobile-${mobileView}${contextCollapsed ? ' is-context-collapsed' : ''}`}>
      {initialLoadError ? (
        <div className="app-load-error" role="alert">
          <span>{initialLoadError}</span>
          <Button
            variant="secondary"
            type="button"
            disabled={isRefreshingInitialData}
            onClick={() => void refreshAll()}
            icon={<RefreshCw size={15} className={isRefreshingInitialData ? 'is-spinning' : ''} />}
          >
            {t('common.retry')}
          </Button>
        </div>
      ) : null}
      <Sidebar
        activeNav={activeNav}
        chatUnreadCount={chatUnreadCount}
        groupUnreadCount={groupUnreadCount}
        settings={settingsForm}
        onNavChange={handleNavChange}
        onOpenSettings={openSettings}
        onSettingsSave={saveSettingsWithLocale}
        contextCollapsed={contextCollapsed}
        onToggleContext={() => setContextCollapsed((current) => !current)}
      />

      <WorkspaceNavigationContext.Provider value={returnRoute ? { label: t('ux.returnTo', { page: t(`nav.${returnRoute.nav}`) }), onReturn: returnToOrigin, destination: returnRoute.nav } : null}>
      <AppErrorBoundary scope="feature" resetKey={`${activeNav}:${activeAgentId}`}>
        <ViewActivityContext.Provider value={chatVisible}>
        <ChatPanel
          agents={agents}
          providers={providers}
          isVisible={chatVisible}
          mainPaneVisible={isDesktop || mobileView === 'main'}
          mode={mountedChatMode ?? 'agents'}
          activeAgentId={mountedChatMode ? activeAgentId : ''}
          onAgentChange={handleAgentChange}
          onAgentEdit={editAgent}
          onOpenAgentSettings={openAgentSettings}
          onOpenMain={openMainPane}
          onBackToList={openListPane}
          onCreateAgent={() => openAgentSettings('')}
          onOpenProviderSettings={() => openSettings('providers')}
          settings={settingsForm}
          openConversationId={pendingConversationId}
          openGroupId={pendingGroupId}
          onConversationOpened={() => setPendingConversationId('')}
          onGroupOpened={() => setPendingGroupId('')}
          latestConversationUpdatedAtByAgent={latestConversationUpdatedAtByAgent}
          onAgentActivity={touchAgentActivity}
          onActivitySnapshot={applySnapshot}
          agentsLoaded={!isLoadingAgents && agents.length > 0}
          onUnreadCountChange={setChatUnreadCount}
          onGroupUnreadCountChange={setGroupUnreadCount}
          onOpenConversation={openConversation}
          onOpenTasks={openTasks}
        />
        </ViewActivityContext.Provider>
        <Suspense fallback={<PanelLoading label={t('sidebar.loading')} />}>
        {activeNav === 'monitor' && (
          <MonitorPanel
            agents={agents}
            providers={providers}
            settings={settingsForm}
            onSettingsSave={saveSettingsWithLocale}
            onOpenMain={openMainPane}
            onBackToList={openListPane}
          />
        )}
        {TaskPage && (
          <TaskPage
            key={taskPageKey}
            agents={agents}
            view={taskView}
            onViewChange={setTaskView}
            onOpenMain={openMainPane}
            onBackToList={openListPane}
            onOpenConversation={openConversation}
          />
        )}
        {activeNav === 'agents' && (
          <AgentsPanel
            onManageSkills={() => { rememberOrigin(); setActiveNav('skills'); openMainPane(); }}
            agents={agents}
            providers={providers}
            activeAgentId={activeAgentId}
            isLoadingAgents={isLoadingAgents}
            onAgentChange={handleAgentChange}
            onAgentAdd={addAgent}
            onAgentProfileSave={editAgentProfile}
            onAgentRemove={removeAgent}
            onStartChat={(id) => { setActiveAgentId(id); setActiveNav('chat'); setMobileView('main'); }}
            onOpenProviderSettings={() => openSettings('providers')}
            onOpenIpProxies={() => openSettings('proxies')}
            onOpenMain={openMainPane}
            onBackToList={openListPane}
            latestConversationUpdatedAtByAgent={latestConversationUpdatedAtByAgent}
          />
        )}
        {activeNav === 'tools' && (
          <ToolsPanel
            onOpenProviderSettings={() => openSettings('providers')}
            agents={agents}
            providers={providers}
            onOpenIpProxies={() => openSettings('proxies')}
            onOpenMain={openMainPane}
            onBackToList={openListPane}
          />
        )}
        {activeNav === 'skills' && (
          <SkillsPanel
            onOpenMain={openMainPane}
            onBackToList={openListPane}
            onOpenIpProxies={() => openSettings('proxies')}
          />
        )}
        {activeNav === 'settings' && (
          <SettingsPanel
            settingsForm={settingsForm}
            onSettingsFormChange={setSettingsForm}
            onSettingsSave={saveSettingsWithLocale}
            providers={providers}
            activeProviderId={activeProviderId}
            initialSection={settingsSection}
            onProviderChange={setActiveProviderId}
            onProviderAdd={async (payload) => {
              const created = await addProvider(payload);
              await refreshAgents();
              return created;
            }}
            onProviderEdit={async (id, payload) => {
              const updated = await editProvider(id, payload);
              await refreshAgents();
              return updated;
            }}
            onProviderRemove={async (id) => {
              await removeProvider(id);
              await refreshAgents();
            }}
            onOpenMain={openMainPane}
            onBackToList={openListPane}
            onCreateGroup={() => { rememberOrigin(); setActiveNav('groups'); setMobileView('list'); }}
            onSectionChange={setSettingsSection}
          />
        )}
        </Suspense>
      </AppErrorBoundary>
      </WorkspaceNavigationContext.Provider>
    </main>
  );
}

function PanelLoading({ label }: { label: string }) {
  return (
    <section className="main-pane panel-loading" role="status" aria-live="polite" aria-busy="true">
      <span className="panel-loading-spinner" aria-hidden="true" />
      <span>{label}</span>
    </section>
  );
}

function sameDestination(left: WorkspaceRoute, right: WorkspaceRoute) {
  return left.nav === right.nav
    && (left.nav !== 'settings' || left.section === right.section)
    && (!['chat', 'agents'].includes(left.nav) || left.agentId === right.agentId);
}
