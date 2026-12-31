import { resolveTaskRoute } from '../utils/navigationState';
import { useEffect, useRef } from 'react';
import type { MobileView, NavKey, SettingsSection, TaskWorkspaceView } from '../types';

export type WorkspaceRoute = { nav: NavKey; section: SettingsSection; view: MobileView; agentId: string; taskView?: TaskWorkspaceView };
const navKeys = new Set(['chat', 'groups', 'agents', 'tools', 'skills', 'monitor', 'memos', 'tasks', 'settings']);
const sections = new Set(['runtime', 'agent', 'providers', 'proxies', 'channels']);

export function readWorkspaceRoute(): Partial<WorkspaceRoute> {
  const params = new URLSearchParams(window.location.hash.replace(/^#/, ''));
  const page = params.get('page');
  const section = params.get('section') ?? '';
  const view = page === 'scheduling' ? 'main' : params.get('view');
  const taskRoute = resolveTaskRoute(page, params.get('tab') ?? params.get('taskView') ?? view);
  const nav = taskRoute?.nav ?? page ?? '';
  return {
    ...(navKeys.has(nav) ? { nav: nav as NavKey } : {}),
    ...(sections.has(section) ? { section: section as SettingsSection } : {}),
    ...taskRoute,
    ...(view === 'list' || view === 'main' ? { view } : nav === 'memos' || nav === 'tasks' ? { view: 'main' } : {}),
    ...(params.has('agent') ? { agentId: params.get('agent') ?? '' } : {}),
  };
}

function routeHash(route: WorkspaceRoute) {
  const params = new URLSearchParams({ page: route.nav, section: route.section, view: route.view, agent: route.agentId });
  if (route.taskView && route.taskView !== 'manual' && route.taskView !== 'notes') params.set('tab', route.taskView);
  return `#${params}`;
}

/** Hash routing works with both the embedded server and the Vite development server. */
export function useWorkspaceHistory(route: WorkspaceRoute, restore: (route: Partial<WorkspaceRoute>) => void) {
  const restoreRef = useRef(restore);
  restoreRef.current = restore;
  const initializedRef = useRef(false);
  const navigatingRef = useRef(false);
  useEffect(() => {
    const onNavigation = () => {
      navigatingRef.current = true;
      restoreRef.current(readWorkspaceRoute());
    };
    window.addEventListener('popstate', onNavigation);
    window.addEventListener('hashchange', onNavigation);
    return () => {
      window.removeEventListener('popstate', onNavigation);
      window.removeEventListener('hashchange', onNavigation);
    };
  }, []);
  const hash = routeHash(route);
  useEffect(() => {
    if (window.location.hash !== hash) {
      if (!initializedRef.current || navigatingRef.current) history.replaceState(null, '', hash);
      else history.pushState(null, '', hash);
    }
    navigatingRef.current = false;
    initializedRef.current = true;
  }, [hash]);
}
