import type { ComponentPropsWithoutRef } from 'react';

type Tone = 'neutral' | 'info' | 'success' | 'warning' | 'danger';

const tones = new Map<string, Tone>([
  ['available', 'success'], ['completed', 'success'], ['done', 'success'], ['connected', 'success'],
  ['running', 'info'], ['testing', 'info'], ['connecting', 'info'], ['pending_binding', 'info'],
  ['pending', 'warning'], ['reconnecting', 'warning'], ['expired', 'warning'], ['session_paused', 'warning'],
  ['failed', 'danger'], ['error', 'danger'], ['unavailable', 'danger'], ['binding_invalid', 'danger'],
]);

type StatusBadgeProps = ComponentPropsWithoutRef<'span'> & {
  status?: string;
  tone?: Tone;
};

export function StatusBadge({ status, tone, className = '', ...props }: StatusBadgeProps) {
  const color = tone ?? (status ? tones.get(status) : undefined) ?? 'neutral';
  return <span {...props} className={`status-badge status-badge--${color} ${className}`.trim()} />;
}
