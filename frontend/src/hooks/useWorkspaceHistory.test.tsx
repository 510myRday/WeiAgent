import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import { readWorkspaceRoute, useWorkspaceHistory, type WorkspaceRoute } from './useWorkspaceHistory';

afterEach(() => { history.replaceState(null, '', window.location.pathname); vi.restoreAllMocks(); });

test('browser history restores page, subsection and editing target without adding another entry', async () => {
  const first: WorkspaceRoute = { nav: 'agents', section: 'runtime', agentId: 'agent-a', view: 'main' };
  const restore = vi.fn();
  const { rerender } = renderHook(({ route }) => useWorkspaceHistory(route, restore), { initialProps: { route: first } });
  const origin = window.location.hash;
  const next: WorkspaceRoute = { nav: 'settings', section: 'providers', agentId: 'agent-a', view: 'main' };
  rerender({ route: next });
  expect(readWorkspaceRoute()).toEqual(next);
  await act(async () => { history.back(); });
  await waitFor(() => expect(restore).toHaveBeenCalledWith(first));
  rerender({ route: first });
  expect(window.location.hash).toBe(origin);
});

test('unknown hash values are not treated as product routes', () => {
  history.replaceState(null, '', '#page=unknown&section=invalid&view=bad');
  expect(readWorkspaceRoute()).toEqual({});
});

test.each([
  ['page=tasks&view=notes', 'memos', 'notes'],
  ['page=tasks&tab=memo&view=main', 'memos', 'notes'],
  ['page=memos', 'memos', 'notes'],
  ['page=tasks', 'tasks', 'manual'],
  ['page=tasks&taskView=manual', 'tasks', 'manual'],
  ['page=tasks&tab=today', 'tasks', 'manual'],
  ['page=tasks&view=all', 'tasks', 'manual'],
  ['page=tasks&tab=invalid', 'tasks', 'manual'],
  ['page=scheduling', 'tasks', 'scheduled'],
  ['page=memos&tab=scheduled', 'tasks', 'scheduled'],
  ['page=memos&tab=manual_without_runs', 'tasks', 'manual_without_runs'],
  ['page=tasks&tab=paused', 'tasks', 'paused'],
])('maps %s to the appropriate workspace', (hash, nav, taskView) => {
  history.replaceState(null, '', '#' + hash);
  expect(readWorkspaceRoute()).toEqual({ nav, view: 'main', taskView });
});

test('navigation round-trips memo and task views without overview tabs', () => {
  const first: WorkspaceRoute = { nav: 'memos', taskView: 'notes', section: 'runtime', agentId: '', view: 'main' };
  const { rerender } = renderHook(({ route }) => useWorkspaceHistory(route, vi.fn()), { initialProps: { route: first } });
  expect(readWorkspaceRoute()).toEqual(first);
  const next: WorkspaceRoute = { ...first, nav: 'tasks', taskView: 'scheduled' };
  rerender({ route: next });
  expect(readWorkspaceRoute()).toEqual(next);
  rerender({ route: { ...next, taskView: 'manual' } });
  expect(readWorkspaceRoute()).toEqual({ ...next, taskView: 'manual' });
  expect(window.location.hash).not.toContain('tab=');
});
