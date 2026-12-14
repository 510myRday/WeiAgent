import type { AvatarIcon } from './types';

export type AvatarPreset = {
  id: string;
  labelKey: string;
  icon: AvatarIcon;
};

export const AVATAR_PRESETS: AvatarPreset[] = [
  { id: 'default', labelKey: 'agentConfig.avatarPreset.default', icon: 'bot' },
  { id: 'sparkle', labelKey: 'agentConfig.avatarPreset.sparkle', icon: 'sparkles' },
  { id: 'energy', labelKey: 'agentConfig.avatarPreset.energy', icon: 'zap' },
  { id: 'love', labelKey: 'agentConfig.avatarPreset.love', icon: 'heart' },
  { id: 'star', labelKey: 'agentConfig.avatarPreset.star', icon: 'star' },
  { id: 'happy', labelKey: 'agentConfig.avatarPreset.happy', icon: 'smile' },
  { id: 'chief', labelKey: 'agentConfig.avatarPreset.chief', icon: 'crown' },
  { id: 'thinker', labelKey: 'agentConfig.avatarPreset.thinker', icon: 'brain' },
  { id: 'navigator', labelKey: 'agentConfig.avatarPreset.navigator', icon: 'compass' },
];

// The source image is intentionally kept as one asset. Each avatar is cropped
// at runtime with CSS background positioning instead of being pre-split into
// nine files.
const AVATAR_TILE_POSITIONS = [
  '2% 2%', '50% 2%', '98% 2%',
  '2% 50%', '50% 50%', '98% 50%',
  '2% 98%', '50% 98%', '98% 98%',
] as const;

export const AVATAR_COLORS = [
  '#22c55e',
  '#2563eb',
  '#8b5cf6',
  '#ec4899',
  '#f97316',
  '#eab308',
  '#06b6d4',
  '#64748b',
];

export function avatarBackground(color: string): string {
  return `${color}18`;
}

export function defaultAvatarColor(icon: AvatarIcon): string {
  const index = AVATAR_PRESETS.findIndex((preset) => preset.icon === icon);
  return AVATAR_COLORS[index >= 0 ? index % AVATAR_COLORS.length : 0];
}

export function getPresetByIcon(icon: string): AvatarPreset {
  return AVATAR_PRESETS.find((p) => p.icon === icon) || AVATAR_PRESETS[0];
}

export function avatarTilePosition(icon: AvatarIcon): string {
  const index = AVATAR_PRESETS.findIndex((preset) => preset.icon === icon);
  return AVATAR_TILE_POSITIONS[index >= 0 ? index : 0];
}


export type AvatarIdentity = {
  icon: AvatarIcon;
  color: string;
};

type ExistingAvatarIdentity = {
  avatar_icon: string;
  avatar_color: string;
};

function normalizedRandom(random: () => number): number {
  return Math.min(0.999999, Math.max(0, random()));
}

function hslToHex(hue: number, saturation: number, lightness: number): string {
  const h = ((hue % 360) + 360) % 360;
  const s = saturation / 100;
  const l = lightness / 100;
  const chroma = (1 - Math.abs(2 * l - 1)) * s;
  const segment = h / 60;
  const x = chroma * (1 - Math.abs((segment % 2) - 1));
  let red = 0;
  let green = 0;
  let blue = 0;

  if (segment < 1) {
    [red, green] = [chroma, x];
  } else if (segment < 2) {
    [red, green] = [x, chroma];
  } else if (segment < 3) {
    [green, blue] = [chroma, x];
  } else if (segment < 4) {
    [green, blue] = [x, chroma];
  } else if (segment < 5) {
    [red, blue] = [x, chroma];
  } else {
    [red, blue] = [chroma, x];
  }

  const offset = l - chroma / 2;
  return `#${[red, green, blue]
    .map((value) => Math.round((value + offset) * 255).toString(16).padStart(2, '0'))
    .join('')}`;
}

/** Generate a vivid random avatar color that remains visible on light surfaces. */
export function randomAvatarColor(random: () => number = Math.random): string {
  const hue = normalizedRandom(random) * 360;
  const saturation = 58 + normalizedRandom(random) * 24;
  const lightness = 44 + normalizedRandom(random) * 14;
  return hslToHex(hue, saturation, lightness);
}

/** Pick a random preset and a color not already used by the same preset. */
export function randomAvatarIdentity(
  existing: ExistingAvatarIdentity[] = [],
  random: () => number = Math.random,
): AvatarIdentity {
  const preset = AVATAR_PRESETS[Math.floor(normalizedRandom(random) * AVATAR_PRESETS.length)];
  let color = randomAvatarColor(random);

  for (let attempt = 0; attempt < 24; attempt += 1) {
    const conflicts = existing.some((identity) => (
      identity.avatar_icon === preset.icon
      && identity.avatar_color.toLowerCase() === color.toLowerCase()
    ));
    if (!conflicts) break;
    color = randomAvatarColor(random);
  }

  return { icon: preset.icon, color };
}
