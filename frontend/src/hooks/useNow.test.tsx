import { act, render } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import { useNow } from './useNow';
import { ViewActivityContext } from './useViewActivity';

afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

test('many visible clocks share one timer, suspended views and unmount release it', async () => {
  vi.useFakeTimers();
  function Clock() { return <span>{useNow()}</span>; }
  const view = (active: boolean) => <ViewActivityContext.Provider value={active}><Clock /><Clock /><Clock /></ViewActivityContext.Provider>;
  const { rerender, unmount } = render(view(true));
  expect(vi.getTimerCount()).toBe(1);
  await act(async () => { await vi.advanceTimersByTimeAsync(2000); });
  expect(vi.getTimerCount()).toBe(1);
  rerender(view(false));
  expect(vi.getTimerCount()).toBe(0);
  rerender(view(true));
  expect(vi.getTimerCount()).toBe(1);
  unmount();
  expect(vi.getTimerCount()).toBe(0);
});

test('the shared clock sleeps while the document is hidden', () => {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(false);
  function Clock() { return <span>{useNow()}</span>; }
  const { unmount } = render(<Clock />);
  hidden.mockReturnValue(true);
  act(() => document.dispatchEvent(new Event('visibilitychange')));
  expect(vi.getTimerCount()).toBe(0);
  hidden.mockReturnValue(false);
  act(() => document.dispatchEvent(new Event('visibilitychange')));
  expect(vi.getTimerCount()).toBe(1);
  unmount();
});
