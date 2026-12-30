import { useI18n } from '../../i18n';
import type { CodingAgentModel, ModelOptions } from '../../toolTypes';

type Props = {
  model: CodingAgentModel;
  values?: ModelOptions;
  disabled?: boolean;
  group: 'reasoning' | 'advanced' | 'composer';
  onChange: (values: ModelOptions) => void;
};

function optionKind(id: string) {
  switch (id) {
    case 'reasoningEffort':
    case 'reasoning_effort':
    case 'thinkingLevel':
    case 'thinking_level':
    case 'effort':
      return 'reasoning';
    case 'serviceTier':
    case 'cyberAccessProgram':
      return id;
    default:
      return undefined;
  }
}

export function CodingModelOptions({ model, values, disabled, group, onChange }: Props) {
  const { t } = useI18n();
  const inline = group === 'composer';
  return model.options?.map(option => {
    const kind = optionKind(option.id);
    if (!inline && (group === 'reasoning') !== (kind === 'reasoning')) return null;

    const id = 'model-option-' + option.id;
    const label = kind ? t(`tools.codingAgent.${kind}`) : option.id;
    const format = (value: ModelOptions[string]) => {
      const raw = String(value);
      if (kind === 'reasoning') {
        const level = raw === 'xhigh' ? 'x_high' : raw === 'none' ? 'off' : raw;
        return t(`chat.thinkingLevel.${level}`, undefined, raw);
      }
      if (kind === 'serviceTier' || kind === 'cyberAccessProgram') {
        return t(`tools.codingAgent.tier.${raw}`, undefined, raw);
      }
      return raw;
    };
    const prefix = inline ? label + ' · ' : '';
    const select = (
      <select key={id} id={inline ? undefined : id} aria-label={inline ? label : undefined}
        disabled={disabled} value={JSON.stringify(values?.[option.id]) ?? ''}
        onChange={event => {
          const next = { ...values };
          if (event.target.value) next[option.id] = JSON.parse(event.target.value);
          else delete next[option.id];
          onChange(next);
        }}>
        <option value="">{prefix}{t('tools.codingAgent.optionDefault')}{!inline && option.default != null && ' · ' + format(option.default)}</option>
        {option.values.map(value => <option key={JSON.stringify(value)} value={JSON.stringify(value)}>{prefix}{format(value)}</option>)}
      </select>
    );
    return inline ? select : (
      <div key={id} className="setting-row">
        <div className="setting-info"><label htmlFor={id}>{label}</label></div>
        {select}
      </div>
    );
  });
}
