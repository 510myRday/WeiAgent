import { expect, test } from 'vitest';

import {
  defaultImageModelConfig,
  defaultModelConfig,
  normalizeModelConfig,
  parseContextSize,
} from './settingsPanelUtils';

test('new model configs default their context window to 256K', () => {
  expect(defaultModelConfig('chat-model').context_size).toBe(256000);
  expect(defaultImageModelConfig('image-model').context_size).toBe(256000);
  expect(parseContextSize('')).toBe(256000);
  expect(parseContextSize('invalid')).toBe(256000);
});

test('normalizing a model config preserves an explicit 128K context window', () => {
  expect(normalizeModelConfig('chat-model', defaultModelConfig('chat-model')).context_size).toBe(256000);
  expect(normalizeModelConfig('chat-model', {
    ...defaultModelConfig('chat-model'),
    context_size: 128000,
  }).context_size).toBe(128000);
});
