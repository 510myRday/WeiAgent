import { afterEach, expect, test, vi } from 'vitest';
import { pollWhileVisible } from './usePolling';

afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

test('polling does not overlap slow requests and stops after disposal', async () => {
  vi.useFakeTimers();
  let finish: () => void = () => {};
  const refresh = vi.fn(() => new Promise<void>((resolve) => { finish = resolve; }));
  const stop = pollWhileVisible(refresh, 100);
  await vi.advanceTimersByTimeAsync(1000);
  expect(refresh).toHaveBeenCalledTimes(1);
  finish();
  await vi.advanceTimersByTimeAsync(100);
  expect(refresh).toHaveBeenCalledTimes(2);
  stop();
  finish();
  await vi.advanceTimersByTimeAsync(1000);
  expect(refresh).toHaveBeenCalledTimes(2);
});

test('polling suspends in a hidden tab and refreshes on return', async () => {
  vi.useFakeTimers();
  const hidden = vi.spyOn(document, 'hidden', 'get').mockReturnValue(true);
  const refresh = vi.fn(async () => {});
  const stop = pollWhileVisible(refresh, 100);
  await vi.advanceTimersByTimeAsync(1000);
  expect(refresh).not.toHaveBeenCalled();
  hidden.mockReturnValue(false);
  document.dispatchEvent(new Event('visibilitychange'));
  await vi.advanceTimersByTimeAsync(0);
  expect(refresh).toHaveBeenCalledOnce();
  stop();
});
