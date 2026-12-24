import type { MobileView, NavKey } from '../types';

export const NAVIGATION_STATE_STORAGE_KEY = 'weiagent:navigation:v1';

type PersistedNavigationState = {
  activeNav: NavKey;
  mobileView: MobileView;
  activeAgentId: string;
  activeGroupId: string;
  conversationIdByScope: Record<string, string>;
};

const NAV_KEYS: NavKey[] = [
  'chat',
  'groups',
  'monitor',
  'agents',
  'tools',
  'skills',
  'tasks',
  'settings',
];

const MOBILE_VIEWS: MobileView[] = ['list', 'main'];

function isNavKey(value: unknown): value is NavKey {
  return typeof value === 'string' && NAV_KEYS.includes(value as NavKey);
}

function isMobileView(value: unknown): value is MobileView {
  return typeof value === 'string' && MOBILE_VIEWS.includes(value as MobileView);
}

function normalizeConversationMap(value: unknown): Record<string, string> {
  if (!value || typeof value !== 'object' || Array.isArray(value)) return {};
  return Object.fromEntries(
    Object.entries(value).filter((entry): entry is [string, string] => (
      entry[0].length > 0 && typeof entry[1] === 'string' && entry[1].length > 0
    )),
  );
}

function readNavigationState(): PersistedNavigationState {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(NAVIGATION_STATE_STORAGE_KEY) ?? '{}');
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error('Invalid navigation state');
    }
    const record = parsed as Record<string, unknown>;
    return {
      activeNav: record.activeNav === 'scheduling' ? 'tasks' : isNavKey(record.activeNav) ? record.activeNav : 'chat',
      mobileView: isMobileView(record.mobileView) ? record.mobileView : 'list',
      activeAgentId: typeof record.activeAgentId === 'string' ? record.activeAgentId : '',
      activeGroupId: typeof record.activeGroupId === 'string' ? record.activeGroupId : '',
      conversationIdByScope: normalizeConversationMap(record.conversationIdByScope),
    };
  } catch {
    return {
      activeNav: 'chat',
      mobileView: 'list',
      activeAgentId: '',
      activeGroupId: '',
      conversationIdByScope: {},
    };
  }
}

function writeNavigationState(patch: Partial<PersistedNavigationState>): void {
  const next = { ...readNavigationState(), ...patch };
  try {
    window.localStorage.setItem(NAVIGATION_STATE_STORAGE_KEY, JSON.stringify(next));
  } catch {
    // Storage may be unavailable in privacy-restricted browser contexts.
  }
}

export function readPersistedActiveNav(): NavKey {
  return readNavigationState().activeNav;
}

export function writePersistedActiveNav(activeNav: NavKey): void {
  writeNavigationState({ activeNav });
}

export function readPersistedMobileView(): MobileView {
  return readNavigationState().mobileView;
}

export function writePersistedMobileView(mobileView: MobileView): void {
  writeNavigationState({ mobileView });
}

export function readPersistedActiveAgentId(): string {
  return readNavigationState().activeAgentId;
}

export function writePersistedActiveAgentId(activeAgentId: string): void {
  writeNavigationState({ activeAgentId });
}

export function readPersistedActiveGroupId(): string {
  return readNavigationState().activeGroupId;
}

export function writePersistedActiveGroupId(activeGroupId: string): void {
  writeNavigationState({ activeGroupId });
}

export function readPersistedConversationId(scopeId: string): string {
  if (!scopeId) return '';
  return readNavigationState().conversationIdByScope[scopeId] ?? '';
}

export function writePersistedConversationId(scopeId: string, conversationId: string): void {
  if (!scopeId || !conversationId) return;
  const conversationIdByScope = readNavigationState().conversationIdByScope;
  conversationIdByScope[scopeId] = conversationId;
  writeNavigationState({ conversationIdByScope });
}
