import { Pencil, ShieldCheck } from 'lucide-react';
import { IconButton, InheritToggle, Toggle } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { AgentToolsConfig, AgentToolsOverrides } from '../../toolTypes';
import type { ModelProvider } from '../../types';
import { builtinTools, type BuiltinToolKey } from './builtinTools';

type Props = {
  config: AgentToolsConfig;
  overrides: AgentToolsOverrides;
  providers: ModelProvider[];
  onChange: (next: AgentToolsOverrides) => void;
  onEdit: (key: BuiltinToolKey) => void;
};

export function BuiltinToolRows({ config, overrides, providers, onChange, onEdit }: Props) {
  const { t } = useI18n();
  const image = config.image_generation;
  const imageBound = image.model_id && providers.some((provider) => (
    provider.id === image.provider_id && provider.provider_type === 'openai_images'
    && provider.models.includes(image.model_id ?? '')
  ));

  function setEnabled(key: BuiltinToolKey, enabled?: boolean) {
    const next = { ...overrides[key] };
    if (enabled === undefined) delete next.enabled;
    else next.enabled = enabled;
    onChange({ ...overrides, [key]: next });
  }

  return builtinTools(t).map(({ key, name, description, enabled: label }) => {
    const inherited = overrides[key]?.enabled === undefined;
    const enabled = Boolean(config[key]?.enabled);
    const source = t(inherited ? 'tools.inheritsDefault' : 'tools.agentOverride');
    const needsBinding = key === 'image_generation' && !imageBound && !enabled;
    const needsServer = key === 'coding_agent' && !config.coding_agent.mcp_server_id;
    const canConfigureBinding = key === 'coding_agent' || key === 'image_generation';
    return (
      <div key={key} className="agent-tool-row">
        <div className="agent-tool-row__body">
          <div className="agent-tool-row__title">
            <strong>{name}</strong>
            <span className="mini-status-badge"><ShieldCheck size={12} />{t('tools.builtinBadge')}</span>
          </div>
          <small>{description}</small>
          <span className="agent-tool-row__source">
            {key === 'terminal' ? t('tools.terminal.agentOverviewInheritance', {
              enabled: source,
              permission: t(overrides.terminal.permission_mode === undefined ? 'tools.inheritsDefault' : 'tools.agentOverride'),
            }) : source}
          </span>
        </div>
        <div className="agent-tool-row__actions">
          <InheritToggle
            inherited={inherited}
            onChange={(inherit) => setEnabled(key, inherit ? undefined : enabled)}
            label={t('tools.terminal.inheritDefault')}
          />
          <Toggle
            label={label}
            title={t(enabled ? 'tools.enabled' : 'tools.disabled')}
            checked={enabled}
            disabled={inherited || needsBinding || needsServer}
            onChange={(value) => setEnabled(key, value)}
          />
          <IconButton
            type="button"
            variant="ghost"
            className="agent-tool-edit"
            onClick={() => onEdit(key)}
            disabled={inherited && !canConfigureBinding}
            label={t('tools.editTool')}
          >
            <Pencil size={17} />
          </IconButton>
        </div>
      </div>
    );
  });
}
