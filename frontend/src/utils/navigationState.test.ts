import { beforeEach, expect, test } from 'vitest';
import {
  NAVIGATION_STATE_STORAGE_KEY,
  readPersistedActiveAgentId,
  readPersistedActiveGroupId,
  readPersistedActiveNav,
  readPersistedTaskView,
  readPersistedConversationId,
  readPersistedMobileView,
  writePersistedActiveAgentId,
  writePersistedActiveGroupId,
  writePersistedActiveNav,
  writePersistedConversationId,
  writePersistedMobileView,
} from './navigationState';

beforeEach(() => localStorage.clear());

test('persists the active navigation and chat selection independently', () => {
  writePersistedActiveNav('groups');
  writePersistedMobileView('main');
  writePersistedActiveAgentId('agent-2');
  writePersistedActiveGroupId('team');
  writePersistedConversationId('agent-2', 'agent-topic');
  writePersistedConversationId('group:team', 'group-topic');

  expect(readPersistedActiveNav()).toBe('groups');
  expect(readPersistedMobileView()).toBe('main');
  expect(readPersistedActiveAgentId()).toBe('agent-2');
  expect(readPersistedActiveGroupId()).toBe('team');
  expect(readPersistedConversationId('agent-2')).toBe('agent-topic');
  expect(readPersistedConversationId('group:team')).toBe('group-topic');
});

test.each([
  ['scheduling', undefined, 'scheduled'],
  ['today', undefined, 'manual'],
  ['all', undefined, 'manual'],
  ['tasks', 'today', 'manual'],
  ['tasks', 'all', 'manual'],
  ['tasks', 'scheduling', 'scheduled'],
  ['memos', 'paused', 'paused'],
])('migrates stored navigation %s / %s to Tasks', (activeNav, taskView, expected) => {
  localStorage.setItem(NAVIGATION_STATE_STORAGE_KEY, JSON.stringify({ activeNav, taskView }));
  expect(readPersistedActiveNav()).toBe('tasks');
  expect(readPersistedTaskView()).toBe(expected);
});

test('stores Memos and Tasks separately', () => {
  writePersistedActiveNav('tasks');
  expect(readPersistedActiveNav()).toBe('tasks');
  writePersistedActiveNav('memos');
  expect(readPersistedActiveNav()).toBe('memos');
});

test('does not leak a conversation selection into another agent or group', () => {
  writePersistedConversationId('group:team', 'group-topic');

  expect(readPersistedConversationId('group:other')).toBe('');
  expect(readPersistedConversationId('agent-1')).toBe('');
});

test('falls back safely when the stored navigation payload is invalid', () => {
  localStorage.setItem(NAVIGATION_STATE_STORAGE_KEY, '{not-json');

  expect(readPersistedActiveNav()).toBe('chat');
  expect(readPersistedMobileView()).toBe('list');
  expect(readPersistedActiveAgentId()).toBe('');
  expect(readPersistedActiveGroupId()).toBe('');
  expect(readPersistedConversationId('group:team')).toBe('');
});
