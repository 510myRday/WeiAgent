import { afterEach, expect, test, vi } from 'vitest';
import { readPlanMode, writePlanMode } from './planModeStorage';

afterEach(() => {
  vi.unstubAllGlobals();
  sessionStorage.clear();
});

test('a draft migrates once to the new conversation in its own scope', () => {
  writePlanMode('a', '', true);
  expect(readPlanMode('b', 'one')).toBe(false);
  expect(readPlanMode('a', 'one')).toBe(true);
  expect(readPlanMode('a', 'two')).toBe(false);
  expect(readPlanMode('a', 'one')).toBe(true);
  writePlanMode('a', 'one', false);
  expect(readPlanMode('a', 'one')).toBe(false);
});

test('denied session storage does not break chat', () => {
  vi.stubGlobal('sessionStorage', undefined);
  expect(readPlanMode('a', 'one')).toBe(false);
  expect(() => writePlanMode('a', 'one', true)).not.toThrow();
});
