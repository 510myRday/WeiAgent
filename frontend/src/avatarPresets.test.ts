import { describe, expect, test } from 'vitest';

import { randomAvatarColor, randomAvatarIdentity } from './avatarPresets';

function sequenceRandom(values: number[]): () => number {
  let index = 0;
  return () => values[Math.min(index++, values.length - 1)] ?? 0.5;
}

describe('random avatar identity', () => {
  test('generates a valid vivid hex color', () => {
    expect(randomAvatarColor(sequenceRandom([0, 0, 0]))).toBe('#b12f2f');
    expect(randomAvatarColor(sequenceRandom([0.5, 0.5, 0.5]))).toMatch(/^#[0-9a-f]{6}$/);
  });

  test('randomizes the preset and retries when the existing icon/color pair is taken', () => {
    const first = randomAvatarIdentity([], sequenceRandom([0, 0, 0, 0]));
    expect(first).toEqual({ icon: 'bot', color: '#b12f2f' });

    const next = randomAvatarIdentity(
      [{ avatar_icon: first.icon, avatar_color: first.color }],
      sequenceRandom([0, 0, 0, 0, 0.5, 0.5, 0.5]),
    );
    expect(next.icon).toBe('bot');
    expect(next.color).not.toBe(first.color);
  });

  test('can pick any avatar preset', () => {
    const identity = randomAvatarIdentity([], sequenceRandom([0.999, 0.4, 0.4, 0.4]));
    expect(identity.icon).toBe('compass');
  });
});
