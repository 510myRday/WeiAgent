import { useState, type ReactNode } from 'react';
import { ChevronDown, ChevronUp } from 'lucide-react';
import { useI18n } from '../../i18n';

const DESCRIPTION_COLLAPSE_LENGTH = 180;

export function ExpandableDescription({ description, prefix }: { description: string; prefix?: ReactNode }) {
  const { t } = useI18n();
  const [expanded, setExpanded] = useState(false);
  const collapsible = description.length > DESCRIPTION_COLLAPSE_LENGTH;
  const Icon = expanded ? ChevronUp : ChevronDown;

  return (
    <div className="expandable-description">
      <p className={collapsible && !expanded ? 'is-collapsed' : undefined}>{prefix}{description}</p>
      {collapsible && (
        <button type="button" aria-expanded={expanded} onClick={() => setExpanded((value) => !value)}>
          <Icon size={15} aria-hidden="true" />
          {expanded ? t('tools.mcp.collapseDescription') : t('tools.mcp.expandDescription')}
        </button>
      )}
    </div>
  );
}
