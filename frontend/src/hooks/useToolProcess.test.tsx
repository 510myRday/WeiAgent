import { act, render } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import { listToolProcesses } from '../api';
import { useToolProcess } from './useToolProcess';
import { ViewActivityContext } from './useViewActivity';

vi.mock('../api', () => ({ listToolProcesses: vi.fn(async () => []) }));
afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

test('process consumers share one poll and hidden views release the poll and listener', async () => {
  vi.useFakeTimers();
  vi.mocked(listToolProcesses).mockResolvedValue([{ process_id: 'one', agent_id: 'agent', status: 'running' }] as Awaited<ReturnType<typeof listToolProcesses>>);
  const removeListener = vi.spyOn(document, 'removeEventListener');
  function Process() { useToolProcess('one', 'agent'); return null; }
  const view = (active: boolean) => <ViewActivityContext.Provider value={active}><Process /><Process /></ViewActivityContext.Provider>;
  const { rerender, unmount } = render(view(true));
  await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  expect(listToolProcesses).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(1);
  rerender(view(false));
  expect(vi.getTimerCount()).toBe(0);
  expect(removeListener).toHaveBeenCalledWith('visibilitychange', expect.any(Function));
  await act(async () => { await vi.advanceTimersByTimeAsync(5000); });
  expect(listToolProcesses).toHaveBeenCalledOnce();
  rerender(view(true));
  await act(async () => { await vi.advanceTimersByTimeAsync(0); });
  expect(listToolProcesses).toHaveBeenCalledTimes(2);
  unmount();
  expect(vi.getTimerCount()).toBe(0);
});
