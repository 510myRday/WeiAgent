import type { ButtonHTMLAttributes, ReactNode } from 'react';

type ControlSize = 'sm' | 'md' | 'lg';

type ButtonVariant = 'primary' | 'secondary' | 'ghost' | 'danger';

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: ButtonVariant;
  size?: ControlSize;
  icon?: ReactNode;
};

export function Button({
  variant = 'secondary',
  size = 'md',
  icon,
  className = '',
  children,
  type = 'button',
  ...props
}: ButtonProps) {
  return (
    <button type={type} className={['button', `button-${variant}`, size !== 'md' ? `button-size-${size}` : '', className].filter(Boolean).join(' ')} {...props}>
      {icon}
      {children !== undefined && children !== null ? <span>{children}</span> : null}
    </button>
  );
}

type IconButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  variant?: 'default' | 'ghost' | 'danger' | 'rail';
  size?: ControlSize;
  label: string;
  active?: boolean;
};

export function IconButton({
  variant = 'default',
  size = 'md',
  label,
  active = false,
  className = '',
  children,
  title,
  type = 'button',
  ...props
}: IconButtonProps) {
  return (
    <button
      className={[
        'icon-button',
        `icon-button-${variant}`,
        size !== 'md' ? `icon-button-size-${size}` : '',
        active ? 'is-active' : '',
        className,
      ].filter(Boolean).join(' ')}
      title={title ?? label}
      aria-label={label}
      type={type}
      {...props}
    >
      {children}
    </button>
  );
}
