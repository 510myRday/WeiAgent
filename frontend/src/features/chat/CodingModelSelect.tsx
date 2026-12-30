import { ExternalLink } from 'lucide-react';
import { IconButton } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { CodingAgentProvider } from '../../toolTypes';

type Props = {
  allowAuto?: boolean;
  provider?: CodingAgentProvider;
  settingsUrl?: string | null;
  value: string;
  disabled?: boolean;
  onSelect: (id: string) => void;
};

export function CodingModelSelect({ allowAuto = false, provider, settingsUrl, value, disabled, onSelect }: Props) {
  const { t } = useI18n();
  const models = provider?.models ?? [];
  const url = settingsUrl ? new URL(settingsUrl) : null;
  if (url && provider) url.searchParams.set('instanceId', provider.provider_instance_id);
  return <div className="coding-model">
    <select id={allowAuto ? 'coding-agent-model' : undefined} aria-label={t('tools.codingAgent.model')} value={value}
      disabled={disabled} onChange={event => onSelect(event.target.value)}>
      <option value="" disabled={!allowAuto}>{t(allowAuto ? 'tools.codingAgent.autoModel' : 'tools.codingAgent.chooseModel')}</option>
      {value && !models.some(model => model.id === value) && <option disabled value={value}>{value}</option>}
      {models.map(model => <option key={model.id} value={model.id} title={model.id}>
        {model.favorite ? '★ ' : ''}{model.label || model.id}
      </option>)}
      {Boolean(provider?.omitted_models) && <option disabled value="">{t('tools.codingAgent.incompleteModels')}</option>}
    </select>
    {url && <IconButton label={t('tools.codingAgent.providerSettings')} onClick={() => window.open(url.href, '_blank', 'noopener,noreferrer')}>
      <ExternalLink size={15} />
    </IconButton>}
  </div>;
}
