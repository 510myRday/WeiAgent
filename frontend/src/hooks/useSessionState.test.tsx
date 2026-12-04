import { act, renderHook } from '@testing-library/react';
import { expect, test } from 'vitest';
import { useSessionState } from './useSessionState';

test('a change of editing scope restores that scope without writing the previous value into it', () => {
  sessionStorage.clear();
  const { result, rerender } = renderHook(({ scope }) => useSessionState(scope, ''), { initialProps: { scope: 'a' } });
  act(() => result.current[1]('Draft A'));
  rerender({ scope: 'b' });
  expect(result.current[0]).toBe('');
  act(() => result.current[1]('Draft B'));
  rerender({ scope: 'a' });
  expect(result.current[0]).toBe('Draft A');
  rerender({ scope: 'b' });
  expect(result.current[0]).toBe('Draft B');
});
