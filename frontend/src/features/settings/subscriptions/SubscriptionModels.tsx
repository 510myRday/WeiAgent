import { useEffect, useRef, useState } from 'react';
import { RefreshCw } from 'lucide-react';
import { chatGpt } from '../../../api/chatgpt';
import { Button, useFeedback } from '../../../components/ui';
import { useI18n } from '../../../i18n';
import { DEFAULT_CONTEXT_SIZE } from '../../../modelDefaults';
import type { ModelProvider, ModelProviderPayload } from '../../../types';
import type { SubscriptionPageProps } from './index';

type Props = {
  provider: ModelProvider;
  disabled: boolean;
  onUpdate: SubscriptionPageProps['onUpdate'];
};

export function SubscriptionModels({ provider, onUpdate, disabled }: Props) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [syncing, setSyncing] = useState(false);
  const [pending, setPending] = useState<Partial<ModelProviderPayload>>();
  const models = pending?.models ?? provider.models;
  const configs = pending?.model_configs ?? provider.model_configs;
  const [error, setError] = useState('');
  const catalogRequest = useRef<AbortController>();
  const busy = disabled || syncing || !!pending;
  const all = models.length === configs.length;
  useEffect(() => () => catalogRequest.current?.abort(), []);

  async function fetchCatalog() {
    if (busy || catalogRequest.current) return;
    const controller = new AbortController();
    catalogRequest.current = controller;
    setSyncing(true);
    setError('');
    try {
      const catalog = await chatGpt.catalog(provider.id, controller.signal);
      if (controller.signal.aborted) return;
      if (!catalog.length) throw new Error(t('provider.chatgpt.failed'));
      const previous = new Map(configs.map((config) => [config.model_id, config]));
      const next = catalog.map((model) => previous.get(model.slug) ?? {
        model_id: model.slug, multimodal: model.multimodal, thinking: model.thinking,
        context_size: model.context_size ?? DEFAULT_CONTEXT_SIZE,
      });
      // Seed the selection only on first import. An empty selection can be intentional.
      const enabled = next.map((config) => config.model_id)
        .filter((id) => !previous.size || models.includes(id));
      await onUpdate(provider.id, { models: enabled, model_configs: next });
    } catch (cause) {
      if (!controller.signal.aborted) setError(cause instanceof Error ? cause.message : t('provider.chatgpt.failed'));
    } finally {
      catalogRequest.current = undefined;
      if (!controller.signal.aborted) setSyncing(false);
    }
  }

  async function save(change: Partial<ModelProviderPayload>) {
    setPending(change);
    try {
      await onUpdate(provider.id, change);
    } catch {
      toast.error(t('error.providerSaveFailed'));
    } finally {
      setPending(undefined);
    }
  }

  return (
    <div className="form-card chatgpt-models">
      <div className="chatgpt-row">
        <h3>{t('provider.chatgpt.models')}</h3>
        {!!configs.length && (
          <span className="mini-status-badge">
            {t('provider.chatgpt.selection', { active: models.length, total: configs.length })}
          </span>
        )}
        <Button variant="ghost" disabled={busy} icon={<RefreshCw size={15} />} onClick={fetchCatalog}>
          {t(syncing ? 'provider.fetchingModels' : configs.length ? 'provider.chatgpt.refresh' : 'provider.fetchModels')}
        </Button>
      </div>
      {error && <p role="alert">{error}</p>}
      {!!configs.length && (
        <table aria-label={t('provider.chatgpt.models')}>
          <thead>
            <tr>
              <th scope="col">
                <label className="chatgpt-choice">
                  <input type="checkbox" aria-label={t('provider.chatgpt.all')} disabled={busy} checked={all}
                    ref={(node) => { if (node) node.indeterminate = !all && models.length > 0; }}
                    onChange={() => void save({ models: all ? [] : configs.map((item) => item.model_id) })} />
                  {t('provider.model')}
                </label>
              </th>
              <th scope="col" className="chatgpt-context">{t('provider.contextSize')}</th>
              <th scope="col">{t('provider.multimodal')}</th>
              <th scope="col">{t('provider.thinking')}</th>
            </tr>
          </thead>
          <tbody>
            {configs.map((config) => {
              const id = config.model_id;
              const enabled = models.includes(id);
              return (
                <tr key={id} className={enabled ? 'chatgpt-model' : 'chatgpt-model is-disabled'}>
                  <th scope="row">
                    <label className="chatgpt-choice">
                      <input type="checkbox" checked={enabled} disabled={busy}
                        onChange={() => void save({ models: enabled ? models.filter((item) => item !== id) : [...models, id] })} />
                      {id}
                    </label>
                  </th>
                  <td className="chatgpt-context">{config.context_size.toLocaleString()}</td>
                  {(['multimodal', 'thinking'] as const).map((field) => (
                    <td key={field}>
                      <label className="model-capability-toggle">
                        <input type="checkbox" role="switch" checked={config[field]} disabled={busy || !enabled}
                          aria-label={id + ' ' + t(field === 'thinking' ? 'provider.thinking' : 'provider.multimodal')}
                          onChange={() => void save({
                            model_configs: configs.map((item) =>
                              item === config ? { ...config, [field]: !config[field] } : item),
                          })} />
                        <span className="model-capability-toggle__track" aria-hidden="true" />
                      </label>
                    </td>
                  ))}
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
      <p>{t('provider.chatgpt.hint')}</p>
    </div>
  );
}
