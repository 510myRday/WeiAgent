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
