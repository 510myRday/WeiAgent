import { expect, test } from 'vitest';
import { mapConcurrent } from './async';

test('bounded mapping preserves order without exceeding its I/O budget', async () => {
  let active = 0;
  let maximum = 0;
  const results = await mapConcurrent([1, 2, 3, 4, 5, 6], 2, async (value) => {
    maximum = Math.max(maximum, ++active);
    await new Promise((resolve) => setTimeout(resolve, 2));
    --active;
    return value * 2;
  });
  expect(maximum).toBe(2);
  expect(results).toEqual([2, 4, 6, 8, 10, 12]);
});
