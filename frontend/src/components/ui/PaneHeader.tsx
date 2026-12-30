import type { ReactNode } from 'react';
import { WorkspaceReturn } from '../layout/WorkspaceNavigation';

type PaneHeaderProps = {
  title?: ReactNode;
  description?: ReactNode;
  descriptionLines?: number;
  fullWidthDescription?: boolean;
  eyebrow?: ReactNode;
  leading?: ReactNode;
  actions?: ReactNode;
  variant?: 'pane' | 'page' | 'section';
  className?: string;
  showWorkspaceReturn?: boolean;
};

export function PaneHeader({
  title,
  description,
  descriptionLines,
  fullWidthDescription,
  eyebrow,
  leading,
  actions,
  variant = 'pane',
  className = '',
  showWorkspaceReturn = true,
}: PaneHeaderProps) {
  const contextualReturn = showWorkspaceReturn && variant === 'page'
    ? <WorkspaceReturn />
    : null;

  return (
    <header className={['pane-header', variant === 'page' ? 'config-page-header' : '', variant === 'section' ? 'pane-header-compact' : '', className].filter(Boolean).join(' ')}>
      {leading}
      <div className="pane-title-block">
        {eyebrow ? <p className="pane-eyebrow">{eyebrow}</p> : null}
        {title ? <h2>{title}</h2> : null}
        {description ? (
          <p
            className={[
              descriptionLines && 'pane-description-clamped',
              fullWidthDescription && 'pane-description-wide',
            ].filter(Boolean).join(' ') || undefined}
            style={descriptionLines ? { WebkitLineClamp: descriptionLines } : undefined}
            title={descriptionLines && typeof description === 'string' ? description : undefined}
          >
            {description}
          </p>
        ) : null}
      </div>
      {actions || contextualReturn ? (
        <div className="pane-actions">
          {actions}
          {contextualReturn}
        </div>
      ) : null}
    </header>
  );
}
