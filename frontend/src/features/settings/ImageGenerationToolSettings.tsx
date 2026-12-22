import { useEffect, useState } from 'react';
import { ArrowLeft, RefreshCw } from 'lucide-react';

import type { ModelProvider } from '../../types';
import type { AgentToolsConfig, AgentToolsOverrides, AgentToolsSettings } from '../../toolTypes';
import {
  readAgentToolsConfig,
  readToolDefaults,
  updateAgentToolsConfig,
  updateToolDefaults,
} from '../../api';
import { useI18n } from '../../i18n';
import { Toggle, AutoSaveIndicator, Button, IconButton, InheritToggle } from '../../components/ui';

interface ImageGenerationToolSettingsProps {
  scope: 'defaults' | 'agent';
  agentId?: string;
  providers: ModelProvider[];
  onOpenProviderSettings?: () => void;
  onBack?: () => void;
}

export function ImageGenerationToolSettings({
  scope,
  agentId,
  providers,
  onOpenProviderSettings,
  onBack,
}: ImageGenerationToolSettingsProps) {
  const { t } = useI18n();
  const [config, setConfig] = useState<AgentToolsConfig | null>(null);
  const [settings, setSettings] = useState<AgentToolsSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [loadAttempt, setLoadAttempt] = useState(0);

  const imageProviders = providers.filter((provider) => provider.provider_type === 'openai_images');

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError('');
    const request = scope === 'defaults'
      ? readToolDefaults().then((value) => {
        if (!cancelled) setConfig(value);
      })
      : agentId
        ? readAgentToolsConfig(agentId).then((value) => {
          if (!cancelled) setSettings(value);
        })
        : Promise.reject(new Error(t('tools.imageGeneration.agentRequired')));
    request.catch((requestError: unknown) => {
      if (!cancelled) setError(requestError instanceof Error ? requestError.message : t('tools.imageGeneration.loadFailed'));
    }).finally(() => {
      if (!cancelled) setLoading(false);
    });
    return () => { cancelled = true; };
  }, [agentId, loadAttempt, scope, t]);

  const effective = scope === 'defaults' ? config?.image_generation : settings?.effective.image_generation;
  const overrides = settings?.overrides.image_generation;
  const enabledInherited = scope === 'agent' && overrides?.enabled === undefined;
  const bindingInherited = scope === 'agent'
    && overrides?.provider_id === undefined
    && overrides?.model_id === undefined;
  const selectedProvider = imageProviders.find((provider) => provider.id === effective?.provider_id);
  const models = selectedProvider?.models ?? [];
  const validBinding = Boolean(effective?.provider_id && effective?.model_id && selectedProvider?.models.includes(effective.model_id));

  function patchAgent(patch: Partial<AgentToolsOverrides['image_generation']>) {
    if (!settings) return;
    setSettings({
      ...settings,
      overrides: {
        ...settings.overrides,
        image_generation: {
          ...settings.overrides.image_generation,
          ...patch,
        },
      },
    });
  }

  async function persist(nextConfig: AgentToolsConfig | null, nextSettings: AgentToolsSettings | null) {
    if (saving) return;
    setSaving(true);
    setError('');
    try {
      if (scope === 'defaults' && nextConfig) {
        setConfig(await updateToolDefaults(nextConfig));
      } else if (agentId && nextSettings) {
        setSettings(await updateAgentToolsConfig(agentId, nextSettings.overrides));
      }
    } catch (saveError) {
      setError(saveError instanceof Error ? saveError.message : t('tools.imageGeneration.saveFailed'));
    } finally {
      setSaving(false);
    }
  }

  function changeEnabled(nextEnabled: boolean) {
    if (scope === 'defaults' && config) {
      const next = { ...config, image_generation: { ...config.image_generation, enabled: nextEnabled } };
      setConfig(next);
      void persist(next, null);
      return;
    }
    if (!settings) return;
    patchAgent({ enabled: nextEnabled });
    const next = {
      ...settings,
      overrides: {
        ...settings.overrides,
        image_generation: { ...settings.overrides.image_generation, enabled: nextEnabled },
      },
    };
    void persist(null, next);
  }

  function changeProvider(providerId: string) {
    const provider = imageProviders.find((item) => item.id === providerId);
    const modelId = provider?.models[0] ?? null;
    const enabled = providerId ? undefined : false;
    if (scope === 'defaults' && config) {
      const next = {
        ...config,
        image_generation: {
          ...config.image_generation,
          ...(enabled === undefined ? {} : { enabled }),
          provider_id: providerId || null,
          model_id: modelId,
        },
      };
      setConfig(next);
      void persist(next, null);
      return;
    }
    if (!settings) return;
    const imageGeneration = {
      ...settings.overrides.image_generation,
      ...(enabled === undefined ? {} : { enabled }),
      provider_id: providerId || null,
      model_id: modelId,
    };
    const next = {
      ...settings,
      overrides: {
        ...settings.overrides,
        image_generation: imageGeneration,
      },
    };
    setSettings(next);
    void persist(null, next);
  }

  function changeModel(modelId: string) {
    if (scope === 'defaults' && config) {
      const next = {
        ...config,
        image_generation: {
          ...config.image_generation,
          ...(modelId ? {} : { enabled: false }),
          model_id: modelId || null,
        },
      };
      setConfig(next);
      void persist(next, null);
      return;
    }
    if (!settings) return;
    const imageGeneration = {
      ...settings.overrides.image_generation,
      ...(modelId ? {} : { enabled: false }),
      model_id: modelId || null,
    };
    const next = {
      ...settings,
      overrides: { ...settings.overrides, image_generation: imageGeneration },
    };
    setSettings(next);
    void persist(null, next);
  }

  function setEnabledInherited(inherited: boolean) {
    if (!settings || !effective) return;
    const nextImage = { ...settings.overrides.image_generation };
    if (inherited) delete nextImage.enabled;
    else nextImage.enabled = effective.enabled;
    const next = {
      ...settings,
      overrides: { ...settings.overrides, image_generation: nextImage },
    };
    setSettings(next);
    void persist(null, next);
  }

  function setBindingInherited(inherited: boolean) {
    if (!settings || !effective) return;
    const nextImage = { ...settings.overrides.image_generation };
    if (inherited) {
      delete nextImage.provider_id;
      delete nextImage.model_id;
    } else {
      nextImage.provider_id = effective.provider_id ?? imageProviders[0]?.id ?? null;
      nextImage.model_id = effective.model_id ?? imageProviders[0]?.models[0] ?? null;
    }
    const next = {
      ...settings,
      overrides: { ...settings.overrides, image_generation: nextImage },
    };
    setSettings(next);
    void persist(null, next);
  }

  if (loading) {
    return <div className="terminal-loading-state"><div className="loading-spinner" /><p>{t('tools.terminal.loading')}</p></div>;
  }
  if (!effective) {
    return (
      <div className="terminal-load-error" role="alert">
        <strong>{t('tools.imageGeneration.loadFailed')}</strong>
        <span>{error}</span>
        <Button variant="secondary" type="button" onClick={() => setLoadAttempt((value) => value + 1)} icon={<RefreshCw size={15} />}>
          {t('common.retry')}
        </Button>
      </div>
    );
  }

  return (
    <div className={`terminal-tool-settings-v2 ${scope === 'agent' ? 'is-agent-scope' : 'is-default-scope'}`}>
      {scope === 'agent' ? (
        <div className="tool-config-heading">
          <div className="tool-config-heading__main">
            {onBack ? (
              <IconButton
                type="button"
                variant="ghost"
                className="tool-config-back"
                disabled={saving} onClick={onBack}
                label={t('tools.backToList')}
              >
                <ArrowLeft size={18} />
              </IconButton>
            ) : null}
            <div>
              <h2>{t('tools.imageGeneration.agentConfigTitle')}</h2>
              <p>{t('tools.imageGeneration.agentConfigDesc')}</p>
            </div>
          </div>
        </div>
      ) : null}
      <div className="tool-settings-form terminal-settings-form">
        <section className="settings-card basic-settings-card">
          <div className="card-header">
            <h3>{t('tools.imageGeneration.basicSettings')}</h3>
            <AutoSaveIndicator status={saving ? 'saving' : error ? 'error' : 'idle'} t={t} />
          </div>
          <div className="card-body">
            <div className="setting-row">
              <div className="setting-info">
                <label>{t('tools.imageGeneration.enabled')}</label>
                <p className="setting-desc">{t('tools.imageGeneration.enabledDesc')}</p>
              </div>
              {scope === 'agent' ? (
                <InheritToggle
                  inherited={Boolean(enabledInherited)}
                  disabled={saving}
                  onChange={setEnabledInherited}
                  label={t('tools.terminal.inheritDefault')}
                />
              ) : null}
              <Toggle
                label={t('tools.imageGeneration.enabled')}
                title={effective.enabled ? t('tools.enabled') : t('tools.disabled')}
                checked={effective.enabled}
                disabled={saving || enabledInherited || (!validBinding && !effective.enabled)}
                onChange={changeEnabled}
              />
            </div>
            {imageProviders.length === 0 ? (
              <div className="image-provider-setup">
                <span>{t('tools.imageGeneration.noProviders')}</span>
                {onOpenProviderSettings && <Button onClick={onOpenProviderSettings}>{t('agentConfig.openProviderSettings')}</Button>}
              </div>
            ) : (
              <>
                <div className="setting-row">
                  <div className="setting-info">
                    <label htmlFor="image-generation-provider">{t('tools.imageGeneration.provider')}</label>
                    <p className="setting-desc">{t('tools.imageGeneration.providerDesc')}</p>
                  </div>
                  {scope === 'agent' ? (
                    <InheritToggle
                      inherited={Boolean(bindingInherited)}
                      disabled={saving}
                      onChange={setBindingInherited}
                      label={t('tools.terminal.inheritDefault')}
                    />
                  ) : null}
                  <select
                    id="image-generation-provider"
                    className="image-generation-select"
                    value={effective.provider_id ?? ''}
                    disabled={saving || bindingInherited}
                    onChange={(event) => changeProvider(event.target.value)}
                  >
                    <option value="">{t('tools.imageGeneration.selectProvider')}</option>
                    {imageProviders.map((provider) => (
                      <option key={provider.id} value={provider.id}>{provider.name}</option>
                    ))}
                  </select>
                </div>
                <div className="setting-row">
                  <div className="setting-info">
                    <label htmlFor="image-generation-model">{t('tools.imageGeneration.model')}</label>
                    <p className="setting-desc">{t('tools.imageGeneration.modelDesc')}</p>
                  </div>
                  <select
                    id="image-generation-model"
                    className="image-generation-select"
                    value={effective.model_id ?? ''}
                    disabled={saving || bindingInherited || !selectedProvider}
                    onChange={(event) => changeModel(event.target.value)}
                  >
                    <option value="">{t('tools.imageGeneration.selectModel')}</option>
                    {models.map((model) => <option key={model} value={model}>{model}</option>)}
                  </select>
                </div>
                {!validBinding ? <p className="muted">{t('tools.imageGeneration.bindingRequired')}</p> : null}
              </>
            )}
            {error ? <p className="error-text" role="alert">{error}</p> : null}
          </div>
        </section>
      </div>
    </div>
  );
}
