import { useId } from 'react';
import { Toggle } from './Toggle';

type ToggleFieldProps = {
  label: string;
  hint?: string;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  title?: string;
};

export function ToggleField({ label, hint, ...props }: ToggleFieldProps) {
  const id = useId();
  return (
    <div className="toggle-field">
      <div className="toggle-field-copy">
        <label htmlFor={id}>{label}</label>
        {hint ? <p className="form-field-hint" id={`${id}-hint`}>{hint}</p> : null}
      </div>
      <Toggle {...props} id={id} label={label} aria-describedby={hint ? `${id}-hint` : undefined} />
    </div>
  );
}
