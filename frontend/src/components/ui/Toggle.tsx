import type { InputHTMLAttributes } from 'react';

type ToggleProps = Omit<InputHTMLAttributes<HTMLInputElement>, 'type' | 'onChange' | 'size'> & {
  label: string;
  onChange: (checked: boolean) => void;
};

export function Toggle({ label, onChange, disabled, className = '', title, ...props }: ToggleProps) {
  return (
    <label className={['toggle-switch', disabled ? 'is-disabled' : '', className].filter(Boolean).join(' ')} title={title ?? label}>
      <input {...props} type="checkbox" disabled={disabled} aria-label={label} onChange={(event) => onChange(event.target.checked)} />
      <span className="toggle-slider" aria-hidden="true" />
    </label>
  );
}
