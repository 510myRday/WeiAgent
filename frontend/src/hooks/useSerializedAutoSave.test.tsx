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

test('reverting an edit while its save is in flight persists the restored value last', async () => {
  vi.useFakeTimers();
  let finish!: () => void;
  const persist = vi.fn().mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }))
    .mockResolvedValue(undefined);
  const { result, rerender } = renderHook(({ serialized }) => useSerializedAutoSave({
    contextKey: 'a', enabled: Boolean(serialized), item: { contextKey: 'a', serialized }, persist,
  }), { initialProps: { serialized: '' } });
  act(() => result.current.markPersisted('a', 'original'));
  rerender({ serialized: 'edited' });
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_SAVE_DELAY_MS); });
  rerender({ serialized: 'original' });
  expect(result.current.status).toBe('pending');
  await act(async () => {
    finish();
    expect(await result.current.flushNow()).toBe(true);
  });
  expect(persist.mock.calls.map(([item]) => item.serialized)).toEqual(['edited', 'original']);
  expect(result.current.status).toBe('saved');
});

test('fresh object identities do not reset debounce or repeat successful saves', async () => {
  vi.useFakeTimers();
  const persist = vi.fn(async () => {});
  const onError = vi.fn();
  const { result, rerender } = renderHook(() => useSerializedAutoSave({
    contextKey: 'a', enabled: true, item: { contextKey: 'a', serialized: 'draft' }, persist,
    onSaved: () => { throw new Error('refresh failed'); }, onError,
  }));
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_SAVE_DELAY_MS - 1); });
  rerender();
  await act(async () => { await vi.advanceTimersByTimeAsync(1); });
  expect(result.current.status).toBe('saved');
  expect(onError).toHaveBeenCalledOnce();
  await act(async () => { await vi.advanceTimersByTimeAsync(60000); });
  expect(persist).toHaveBeenCalledOnce();
});

test('a normalized response replaces only the latest valid draft', async () => {
  vi.useFakeTimers();
  const commit = vi.fn();
  let release!: () => void;
  const persist = vi.fn(async ({ serialized }: { serialized: string }) => {
    if (serialized === 'first') await new Promise<void>((done) => { release = done; });
    return { serialized, commit: () => commit(serialized) };
  });
  const { result, rerender } = renderHook(({ serialized }) => useSerializedAutoSave({
    contextKey: 'a', enabled: true, item: { contextKey: 'a', serialized }, persist,
  }), { initialProps: { serialized: 'first' } });
  await act(async () => { await vi.advanceTimersByTimeAsync(AUTO_SAVE_DELAY_MS); });
  rerender({ serialized: 'latest' });
  await act(async () => { release(); await result.current.flushNow(); });
  expect(commit.mock.calls).toEqual([['latest']]);
  expect(result.current.status).toBe('saved');
});

test('an invalid edit cancels an older pending snapshot even on navigation', async () => {
  vi.useFakeTimers();
  const persist = vi.fn();
  const { result, rerender, unmount } = renderHook(({ invalid }) => useSerializedAutoSave({
    contextKey: 'a', enabled: !invalid, invalid, item: { contextKey: 'a', serialized: 'draft' }, persist,
  }), { initialProps: { invalid: false } });
  rerender({ invalid: true });
  expect(result.current.status).toBe('invalid');
  unmount();
  await vi.advanceTimersByTimeAsync(AUTO_SAVE_DELAY_MS);
  expect(persist).not.toHaveBeenCalled();
});
