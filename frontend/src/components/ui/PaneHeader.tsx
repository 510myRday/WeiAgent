import type { ReactNode } from 'react';
import { WorkspaceReturn } from '../layout/WorkspaceNavigation';

type PaneHeaderProps = {
  title: ReactNode;
  description?: ReactNode;
  eyebrow?: ReactNode;
  leading?: ReactNode;
  actions?: ReactNode;
  compact?: boolean;
  className?: string;
  showWorkspaceReturn?: boolean;
};

export function PaneHeader({
  title,
  description,
  eyebrow,
  leading,
  actions,
  compact = false,
  className = '',
  showWorkspaceReturn = true,
}: PaneHeaderProps) {
  const contextualReturn = showWorkspaceReturn && className.split(/\s+/).includes('config-page-header')
    ? <WorkspaceReturn />
    : null;

  return (
    <header className={['pane-header', compact ? 'pane-header-compact' : '', className].filter(Boolean).join(' ')}>
      {leading}
      <div className="pane-title-block">
        {eyebrow ? <p className="pane-eyebrow">{eyebrow}</p> : null}
        <h2>{title}</h2>
        {description ? <p>{description}</p> : null}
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
