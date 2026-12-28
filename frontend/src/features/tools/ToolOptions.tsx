import type { ReactNode } from 'react';
import { ArrowLeft } from 'lucide-react';
import { IconButton, PaneHeader } from '../../components/ui';
import { useI18n } from '../../i18n';

type ToolOptionsProps = {
  agent: boolean;
  title: string;
  description: string;
  onBack?: () => void;
  backDisabled?: boolean;
  actions?: ReactNode;
  children: ReactNode;
};

/** The defaults page already has a heading. Agent overrides own a nested one. */
export function ToolOptions({
  agent, title, description, onBack, backDisabled, actions, children,
}: ToolOptionsProps) {
  const { t } = useI18n();
  return (
    <div className={agent ? 'tool-options surface-card surface-inset is-agent-scope' : 'tool-options is-default-scope'}>
      {agent && (
        <PaneHeader
          variant="section"
          title={title}
          description={description}
          leading={onBack && (
            <IconButton variant="ghost" disabled={backDisabled} onClick={onBack} label={t('tools.backToList')}>
              <ArrowLeft size={18} />
            </IconButton>
          )}
          actions={actions}
        />
      )}
      {children}
    </div>
  );
}
