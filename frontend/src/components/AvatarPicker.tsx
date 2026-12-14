import type { AvatarIcon } from '../types';
import { useI18n } from '../i18n';
import {
  AVATAR_PRESETS,
  avatarBackground,
  avatarTilePosition,
  defaultAvatarColor,
  getPresetByIcon,
} from '../avatarPresets';

export function AvatarBadge({
  icon,
  color,
  size: _size = 18,
  className = 'row-avatar',
}: {
  icon: AvatarIcon;
  color: string;
  size?: number;
  className?: string;
}) {
  const preset = getPresetByIcon(icon);
  const iconOnly = className.split(' ').some((name) => name === 'avatar-icon-only' || name === 'avatar-icon-inline');

  return (
    <span
      className={className}
      style={{
        background: iconOnly ? 'transparent' : avatarBackground(color),
        borderColor: iconOnly ? 'transparent' : color,
        color,
      }}
    >
      <span
        className="avatar-artwork"
        style={{
          backgroundPosition: avatarTilePosition(preset.icon),
        }}
        aria-hidden="true"
      />
    </span>
  );
}

export function AvatarPicker({
  icon,
  color,
  title,
  colorLabel,
  onChange,
}: {
  icon: AvatarIcon;
  color: string;
  title: string;
  colorLabel: string;
  onChange: (next: { icon: AvatarIcon; color: string }) => void;
}) {
  const { t } = useI18n();
  return (
    <div className="avatar-editor">
      <div className="avatar-editor-preview">
        <AvatarBadge icon={icon} color={color} size={24} className="row-avatar circular-avatar" />
        <span>{title}</span>
      </div>
      <div className="avatar-editor-grid" aria-label={title}>
        {AVATAR_PRESETS.map((preset) => (
          <button
            key={preset.id}
            type="button"
            className={'avatar-option' + (preset.icon === icon ? ' active' : '')}
            style={{
              background: avatarBackground(preset.icon === icon ? color : defaultAvatarColor(preset.icon)),
              borderColor: preset.icon === icon ? color : 'transparent',
            }}
            onClick={() => onChange({ icon: preset.icon, color })}
            title={t(preset.labelKey)}
            aria-label={t(preset.labelKey)}
          >
            <AvatarBadge
              icon={preset.icon}
              color={preset.icon === icon ? color : defaultAvatarColor(preset.icon)}
              size={19}
              className="avatar-icon-only"
            />
          </button>
        ))}
      </div>
      <label className="avatar-color-picker">
        <input
          type="color"
          value={color}
          onChange={(event) => onChange({ icon, color: event.target.value })}
          aria-label={colorLabel}
        />
        <span className="avatar-color-swatch" style={{ background: color }} aria-hidden="true" />
        <span className="avatar-color-copy">
          <strong>{colorLabel}</strong>
          <code>{color.toUpperCase()}</code>
        </span>
      </label>
    </div>
  );
}
