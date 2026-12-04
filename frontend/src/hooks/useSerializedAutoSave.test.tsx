import { act, renderHook } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import { AUTO_SAVE_DELAY_MS, useSerializedAutoSave } from './useSerializedAutoSave';

afterEach(() => { vi.useRealTimers(); vi.restoreAllMocks(); });

test('a failed save still retries after navigation so unsaved work is not abandoned', async () => {
  vi.useFakeTimers();
  let fail: (reason: Error) => void = () => {};
  const persist = vi.fn().mockImplementationOnce(() => new Promise<void>((_, reject) => { fail = reject; })).mockResolvedValue(undefined);
  const item = { contextKey: 'a', serialized: 'draft' };
  const { unmount } = renderHook(() => useSerializedAutoSave({ contextKey: 'a', enabled: true, item, persist }));
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_SAVE_DELAY_MS); });
  expect(persist).toHaveBeenCalledOnce();
  unmount();
  await act(async () => { fail(new Error('offline')); });
  await act(async () => { await vi.advanceTimersByTimeAsync(60000); });
  expect(persist).toHaveBeenCalledTimes(2);
  expect(persist).toHaveBeenLastCalledWith(item);
  expect(vi.getTimerCount()).toBe(0);
});

test('a pending edit still flushes when its editor unmounts', async () => {
  vi.useFakeTimers();
  const persist = vi.fn(async () => {});
  const item = { contextKey: 'a', serialized: 'draft' };
  const { unmount } = renderHook(() => useSerializedAutoSave({ contextKey: 'a', enabled: true, item, persist }));
  unmount();
  await act(async () => {});
  expect(persist).toHaveBeenCalledWith(item);
  expect(vi.getTimerCount()).toBe(0);
});
