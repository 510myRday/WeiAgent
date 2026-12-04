import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import { useObjectUrl } from './useObjectUrl';

afterEach(() => vi.restoreAllMocks());

test('a blob that finishes after unmount never creates an orphan URL', async () => {
  let resolveBlob: (blob: Blob) => void = () => {};
  const blob = new Promise<Blob>((resolve) => { resolveBlob = resolve; });
  vi.spyOn(globalThis, 'fetch').mockResolvedValue({ ok: true, blob: () => blob } as Response);
  const create = vi.spyOn(URL, 'createObjectURL').mockReturnValue('blob:late');
  const { unmount } = renderHook(() => useObjectUrl('/api/image', true));
  await act(async () => {});
  unmount();
  await act(async () => resolveBlob(new Blob(['image'])));
  expect(create).not.toHaveBeenCalled();
});

test('changing a source revokes its URL and never shows the previous image', async () => {
  vi.spyOn(globalThis, 'fetch').mockResolvedValue({ ok: true, blob: async () => new Blob(['image']) } as Response);
  vi.spyOn(URL, 'createObjectURL').mockReturnValueOnce('blob:first').mockReturnValueOnce('blob:second');
  const revoke = vi.spyOn(URL, 'revokeObjectURL').mockImplementation(() => {});
  const { result, rerender, unmount } = renderHook(({ source }) => useObjectUrl(source, true), { initialProps: { source: '/first' } });
  await waitFor(() => expect(result.current.url).toBe('blob:first'));
  rerender({ source: '/second' });
  expect(result.current.url).not.toBe('blob:first');
  await waitFor(() => expect(result.current.url).toBe('blob:second'));
  expect(revoke).toHaveBeenCalledWith('blob:first');
  unmount();
  expect(revoke).toHaveBeenCalledWith('blob:second');
});
