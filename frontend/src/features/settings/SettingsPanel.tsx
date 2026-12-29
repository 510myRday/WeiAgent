import '../../styles/configuration.css';
import { lazy, Suspense, useState, useEffect, useRef, useMemo, FormEvent } from 'react';
import {
  ArrowLeft, LayoutTemplate, Plus, Trash2,
} from 'lucide-react';

import type {
  AppSettings,
  IpProxy,
  ModelConfig,
  ModelProvider,
  ModelProviderPayload,
  ProviderType,
  SettingsSection,
} from '../../types';
import type { AgentToolsConfig } from '../../toolTypes';
import { fetchModels, fetchModelsForProvider, listIpProxies, readToolDefaults, updateToolDefaults } from '../../api';
import { useBeforeUnloadGuard } from '../../hooks';
import { useSerializedAutoSave } from '../../hooks/useSerializedAutoSave';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { AutoSaveIndicator, Button, FormField, ListItem, PaneHeader, useFeedback } from '../../components/ui';
import { userErrorMessage } from '../../utils/userError';
import { sortByName } from '../../utils/sort';
import { ProxyPickerDialog } from './web-search/ProxyPickerDialog';
import {
  clearNewProviderDraft,
  loadNewProviderDraft,
  saveNewProviderDraft,
} from './settings-panel/newProviderDraft';
import { protocolPresetByType, providerTemplateById } from './settings-panel/providerTemplates';
import type { ProviderTemplateId } from './settings-panel/providerTemplates';
import {
  buildProviderPayload,
  commitPendingApiKeys,
  defaultProviderForm,
  formFromSerializedSnapshot,
  isMaskedApiKey,
  isValidRuntimeSettings,
  parseExtraBodyText,
  parseModels,
  providerTemplateToForm,
  providerToForm,
  serializeProviderForm,
  serializeRuntimeSettings,
  syncModelConfigs,
} from './settings-panel/settingsPanelUtils';
import type {
  ProviderForm,
} from './settings-panel/settingsPanelUtils';
import { AgentSection, RuntimeSection } from './settings-panel/RuntimeSettingsSections';
import { serializeDefaultsForAutosave } from './web-search/utils';
import { settingsNavigation } from '../../components/layout/settingsNavigation';
import { subscriptionPages } from './subscriptions';
import { ProviderEditorForm } from './settings-panel/ProviderEditorForm';
import { ProviderTemplateDialog } from './settings-panel/ProviderTemplateDialog';

interface SettingsPanelProps {
  settingsForm: AppSettings;
  onSettingsFormChange: (form: AppSettings) => void;
  onSettingsSave: (payload: AppSettings) => Promise<AppSettings>;
  providers: ModelProvider[];
  activeProviderId: string;
  initialSection: SettingsSection;
  onProviderChange: (id: string) => void;
  onProviderAdd: (payload: ModelProviderPayload) => Promise<ModelProvider>;
  onProviderEdit: (id: string, payload: Partial<ModelProviderPayload>) => Promise<ModelProvider>;
  onProviderRemove: (id: string) => Promise<void>;
  onOpenMain: () => void;
  onBackToList: () => void;
  onCreateGroup?: () => void;
  onSectionChange?: (section: SettingsSection) => void;
}

type PendingToolDefaultsSave = {
  contextKey: string;
  serialized: string;
  payload: AgentToolsConfig;
};

const TOOL_DEFAULTS_CONTEXT_KEY = 'global-tool-defaults';
const IpProxySettings = lazy(() => import('./IpProxySettings').then((module) => ({ default: module.IpProxySettings })));
const ChannelSettings = lazy(() => import('./ChannelSettings').then((module) => ({ default: module.ChannelSettings })));


export function SettingsPanel({
  settingsForm,
  onSettingsFormChange,
  onSettingsSave,
  providers,
  activeProviderId,
  initialSection,
  onProviderChange,
  onProviderAdd,
  onProviderEdit,
  onProviderRemove,
  onOpenMain,
  onBackToList,
  onCreateGroup,
  onSectionChange,
}: SettingsPanelProps) {
  const { t } = useI18n();
  const { confirm, toast } = useFeedback();
  const [activeSection, setActiveSection] = useState<SettingsSection>(initialSection);
  const changeSection = (section: SettingsSection) => { setActiveSection(section); onSectionChange?.(section); onOpenMain(); };
  const [providerForm, setProviderForm] = useState(
    () => loadNewProviderDraft()?.form ?? defaultProviderForm,
  );
  const [creatingProvider, setIsSubmittingProvider] = useState(false);
  const [fetchingModels, setFetchingModels] = useState(false);
  const [showApiKey, setShowApiKey] = useState(false);
  const [runtimeDirty, setRuntimeDirty] = useState(false);
  const [providerDirty, setProviderDirty] = useState(false);
  const [advancedOpen, setAdvancedOpen] = useState(
    () => Boolean(loadNewProviderDraft()?.form.extraBodyText.trim()),
  );
  const [providerTemplateDialogOpen, setProviderTemplateDialogOpen] = useState(false);
  const [selectedProviderTemplateId, setSelectedProviderTemplateId] = useState<ProviderTemplateId>(
    () => loadNewProviderDraft()?.templateId ?? 'custom',
  );
  const [pendingProviderTemplateId, setPendingProviderTemplateId] = useState<ProviderTemplateId | null>(null);
  const [proxyCount, setProxyCount] = useState(0);
  const [ipProxies, setIpProxies] = useState<IpProxy[]>([]);
  const [isLoadingIpProxies, setIsLoadingIpProxies] = useState(false);
  const [providerProxyPickerOpen, setProviderProxyPickerOpen] = useState(false);
  const [toolDefaults, setToolDefaults] = useState<AgentToolsConfig | null>(null);
  const [toolDefaultsLoading, setToolDefaultsLoading] = useState(false);
  const [toolDefaultsLoadError, setToolDefaultsLoadError] = useState('');
  const [toolDefaultsRequestKey, setToolDefaultsRequestKey] = useState(0);
  const [toolDefaultsReady, setToolDefaultsReady] = useState(false);

  const providerLoadedIdRef = useRef<string | null>(null);
  const toolDefaultsSaveItem = useMemo<PendingToolDefaultsSave | null>(() => {
    if (!toolDefaultsReady || !toolDefaults) return null;
    const { serialized, payload } = serializeDefaultsForAutosave(toolDefaults, {});
    return {
      contextKey: TOOL_DEFAULTS_CONTEXT_KEY,
      serialized,
      payload,
    };
  }, [toolDefaults, toolDefaultsReady]);

  const {
    status: toolDefaultsAutoSaveStatus,
    retryNow: retryToolDefaultsSaveNow,
    markPersisted: markToolDefaultsPersisted,
  } = useSerializedAutoSave<PendingToolDefaultsSave>({
    contextKey: TOOL_DEFAULTS_CONTEXT_KEY,
    enabled: activeSection === 'agent' && toolDefaultsReady,
    item: toolDefaultsSaveItem,
    persist: async (item) => {
      const updated = await updateToolDefaults(item.payload);
      return {
        serialized: serializeDefaultsForAutosave(updated, {}).serialized,
        commit: () => setToolDefaults(updated),
      };
    },
    onError: (cause, attempt) => {
      if (attempt === 1) {
        toast.error(userErrorMessage(cause, {
          summary: t('settings.toolLoopSaveFailed'),
          recovery: t('error.retryConnection'),
        }));
      }
    },
  });

  const runtimeItem = useMemo(() => {
    if (!runtimeDirty || !isValidRuntimeSettings(settingsForm)) return null;
    return { contextKey: 'runtime', serialized: serializeRuntimeSettings(settingsForm), payload: settingsForm };
  }, [runtimeDirty, settingsForm]);
  const {
    status: autoSaveStatus, retryNow: retryRuntimeSaveNow, markPersisted: markRuntimePersisted,
  } = useSerializedAutoSave({
    contextKey: 'runtime',
    enabled: runtimeDirty,
    invalid: runtimeDirty && !runtimeItem,
    item: runtimeItem,
    persist: async ({ payload }) => {
      const saved = await onSettingsSave(payload);
      return { serialized: serializeRuntimeSettings(saved), commit: () => setRuntimeDirty(false) };
    },
    onError: (cause, attempt) => {
      if (attempt === 1) toast.error(userErrorMessage(cause, {
        summary: t('error.settingsSaveFailed'), recovery: t('error.retryConnection'),
      }));
    },
  });
  useEffect(() => {
    if (!runtimeDirty && isValidRuntimeSettings(settingsForm)) {
      markRuntimePersisted('runtime', serializeRuntimeSettings(settingsForm));
    }
  }, [markRuntimePersisted, runtimeDirty, settingsForm]);

  const editingProvider = Boolean(providerDirty && activeProviderId && providerLoadedIdRef.current === activeProviderId);
  const providerItem = useMemo(() => {
    if (!editingProvider) return null;
    const payload = buildProviderPayload(providerForm);
    return payload ? { contextKey: activeProviderId, serialized: serializeProviderForm(providerForm), payload } : null;
  }, [activeProviderId, editingProvider, providerForm]);
  const {
    status: providerAutoSaveStatus, setStatus: setProviderAutoSaveStatus,
    retryNow: retryProviderSaveNow, markPersisted: markProviderPersisted, resetContext: resetProvider,
  } = useSerializedAutoSave({
    contextKey: activeProviderId,
    enabled: editingProvider,
    invalid: editingProvider && !providerItem,
    item: providerItem,
    persist: async ({ contextKey, payload, serialized }) => {
      const updated = await onProviderEdit(contextKey, payload);
      // Preserve JSON formatting and any uncommitted input. Only apply the
      // server's masked keys when this is still the latest draft.
      const form = formFromSerializedSnapshot(serialized);
      if (updated) {
        form.apiKeys = [...(updated.masked_api_keys ?? [])];
        form.key_strategy = updated.key_strategy ?? 'failover';
      }
      return {
        serialized: serializeProviderForm(form),
        commit: () => {
          setProviderForm((current) => ({ ...form, newKeyText: current.newKeyText }));
          setShowApiKey(false);
          setProviderDirty(false);
        },
      };
    },
    onError: (cause, attempt) => {
      if (attempt === 1) toast.error(userErrorMessage(cause, {
        summary: t('error.providerSaveFailed'), recovery: t('error.checkProviderFields'),
      }));
    },
  });
  const isSubmittingProvider = creatingProvider || providerAutoSaveStatus === 'saving';
  useBeforeUnloadGuard(autoSaveStatus === 'invalid' || providerAutoSaveStatus === 'invalid');

  const activeProvider = providers.find((provider) => provider.id === activeProviderId);
  const selectedProviderTemplate = providerTemplateById[selectedProviderTemplateId];
  const selectedType = activeProvider?.provider_type ?? selectedProviderTemplate.providerType;
  const SubscriptionPage = selectedType && subscriptionPages[selectedType];
  const providerConnectionLocked = !activeProvider && selectedProviderTemplate.fixed;

  useEffect(() => {
    setActiveSection(initialSection);
  }, [initialSection]);

  useEffect(() => {
    if (activeSection !== 'agent' || toolDefaults) return;
    let cancelled = false;
    setToolDefaultsLoading(true);
    setToolDefaultsLoadError('');
    readToolDefaults()
      .then((next) => {
        if (cancelled) return;
        markToolDefaultsPersisted(
          TOOL_DEFAULTS_CONTEXT_KEY,
          serializeDefaultsForAutosave(next, {}).serialized,
        );
        setToolDefaults(next);
        setToolDefaultsReady(true);
      })
      .catch((cause) => {
        if (!cancelled) {
          setToolDefaultsLoadError(userErrorMessage(cause, {
            summary: t('settings.toolLoopLoadFailed'),
          }));
        }
      })
      .finally(() => {
        if (!cancelled) setToolDefaultsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeSection, markToolDefaultsPersisted, t, toolDefaults, toolDefaultsRequestKey]);

  // Refresh the proxy list whenever the provider page is shown so proxies
  // created on the IP proxy page are immediately selectable.
  useEffect(() => {
    if (activeSection !== 'providers') return;
    let cancelled = false;
    setIsLoadingIpProxies(true);
    listIpProxies()
      .then((next) => {
        if (!cancelled) setIpProxies(next);
      })
      .catch(() => {
        if (!cancelled) toast.warning(t('tools.webSearch.ipProxyLoadFailed'));
      })
      .finally(() => {
        if (!cancelled) setIsLoadingIpProxies(false);
      });
    return () => {
      cancelled = true;
    };
  }, [activeSection, t, toast]);

  useEffect(() => {
    if (providerLoadedIdRef.current === activeProviderId) return;
    if (activeProviderId && !activeProvider) return;
    providerLoadedIdRef.current = activeProviderId;

    if (!activeProvider) {
      const draft = loadNewProviderDraft();
      setProviderForm(draft?.form ?? defaultProviderForm);
      setShowApiKey(false);
      setProviderDirty(false);
      setProviderAutoSaveStatus('idle');
      setAdvancedOpen(Boolean(draft?.form.extraBodyText.trim()));
      setSelectedProviderTemplateId(draft?.templateId ?? 'custom');
      return;
    }
    const nextForm = subscriptionPages[activeProvider.provider_type] ? defaultProviderForm : providerToForm(activeProvider);
    const serialized = serializeProviderForm(nextForm);
    setProviderForm(nextForm);
    setShowApiKey(false);
    setProviderDirty(false);
    setProviderAutoSaveStatus('idle');
    setAdvancedOpen(Boolean(nextForm.extraBodyText.trim()));
    setSelectedProviderTemplateId('custom');
    markProviderPersisted(activeProvider.id, serialized);
  }, [activeProvider, activeProviderId, markProviderPersisted, setProviderAutoSaveStatus]);

  useEffect(() => {
    if (!pendingProviderTemplateId || activeProviderId) return;
    const template = providerTemplateById[pendingProviderTemplateId];
    setProviderForm(providerTemplateToForm(template, template.fixed ? t(template.labelKey) : ''));
    setShowApiKey(false);
    setProviderDirty(false);
    setProviderAutoSaveStatus('idle');
    setAdvancedOpen(false);
    setSelectedProviderTemplateId(template.id);
    setPendingProviderTemplateId(null);
  }, [activeProviderId, pendingProviderTemplateId, setProviderAutoSaveStatus, t]);

  // Mirror the unsaved "create provider" form into a module-level draft so it
  // survives navigating to other pages before the user clicks create. The draft
  // is discarded when an existing provider is selected, a template is picked,
  // or creation succeeds.
  useEffect(() => {
    if (activeProviderId || pendingProviderTemplateId) return;
    saveNewProviderDraft({ form: providerForm, templateId: selectedProviderTemplateId });
  }, [activeProviderId, pendingProviderTemplateId, providerForm, selectedProviderTemplateId]);

  function patchRuntimeSettings(patch: Partial<AppSettings>) {
    onSettingsFormChange({ ...settingsForm, ...patch });
    setRuntimeDirty(true);
  }

  function patchToolLoopIterations(value: number) {
    setToolDefaults((current) => current ? {
      ...current,
      max_llm_iterations: Math.min(999, Math.max(1, Math.floor(value) || 1)),
    } : current);
  }

  function retryAgentSettingsSaveNow() {
    retryRuntimeSaveNow();
    retryToolDefaultsSaveNow();
  }

  function changeProviderForm(updater: (current: ProviderForm) => ProviderForm) {
    setProviderForm(updater);
    if (activeProviderId) {
      setProviderDirty(true);
    }
  }

  function confirmDraftReplacement() {
    if (activeProviderId) return true;
    const template = selectedProviderTemplate;
    const initial = providerTemplateToForm(template, template.fixed ? t(template.labelKey) : '');
    if (!providerForm.newKeyText.trim() && serializeProviderForm(providerForm) === serializeProviderForm(initial)) return true;
    return confirm({
      title: t('workspace.replaceProvider'),
      message: t('workspace.replaceProviderHint'),
      confirmLabel: t('workspace.switchProvider'),
      tone: 'danger',
    });
  }

  async function handleProviderChange(id: string) {
    if (id && !await confirmDraftReplacement()) return;
    clearNewProviderDraft();
    onProviderChange(id);
  }

  async function handleProviderTemplateSelect(templateId: ProviderTemplateId) {
    if (!await confirmDraftReplacement()) return;
    setProviderTemplateDialogOpen(false);
    clearNewProviderDraft();
    setPendingProviderTemplateId(templateId);
    if (activeProviderId) onProviderChange('');
  }

  async function handleProviderSubmit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (activeProvider) {
      retryProviderSaveNow();
      return;
    }
    // Fold a typed-but-not-yet-added key into the pool before validating.
    const committedForm = commitPendingApiKeys(providerForm);
    if (committedForm !== providerForm) {
      setProviderForm(committedForm);
    }
    const payload = buildProviderPayload(committedForm);
    if (!payload) {
      toast.warning(t('error.providerValidation'));
      return;
    }
    setIsSubmittingProvider(true);
    try {
      const created = await onProviderAdd(payload);
      clearNewProviderDraft();
      toast.success(t('notification.providerCreated'));
      // Keep the editor aligned with the persisted provider. The response
      // contains masked keys, so the new plaintext value is never retained in
      // the form while the saved key remains visible and editable.
      setProviderForm(providerToForm(created));
    } catch (cause) {
      toast.error(userErrorMessage(cause, {
        summary: t('error.providerSaveFailed'),
        recovery: t('error.checkProviderFields'),
      }));
    } finally {
      setIsSubmittingProvider(false);
    }
  }

  async function handleDeleteProvider() {
    if (!activeProvider) return;
    const confirmed = await confirm({
      title: t('provider.delete'),
      message: t('provider.deleteConfirm', { name: activeProvider.name }),
      confirmLabel: t('common.delete'),
      tone: 'danger',
    });
    if (!confirmed) return;
    try {
      await onProviderRemove(activeProvider.id);
      resetProvider(activeProvider.id);
      toast.success(t('notification.providerDeleted'));
    } catch (cause) {
      toast.error(userErrorMessage(cause, {
        summary: t('error.providerDeleteFailed'),
        recovery: t('error.retryConnection'),
      }));
    }
  }

  async function handleFetchModels() {
    const parsedExtraBody = parseExtraBodyText(providerForm.extraBodyText);
    if (parsedExtraBody.status === 'invalid') {
      toast.warning(t('error.invalidJson'));
      return;
    }
    const extraBody = parsedExtraBody.value;
    const baseUrl = providerForm.base_url.trim();
    // Probe with the first not-yet-saved key (including one still sitting in
    // the add-key input); masked entries only exist server-side.
    const apiKey = commitPendingApiKeys(providerForm).apiKeys
      .map((key) => key.trim())
      .find((key) => key && !isMaskedApiKey(key)) ?? '';
    const canUseStoredKey = Boolean(
      activeProvider
      && activeProvider.has_api_key
      && !apiKey
      && baseUrl === activeProvider.base_url
      && providerForm.provider_type === activeProvider.provider_type,
    );
    if (!baseUrl) {
      toast.warning(t('provider.fetchModelsMissingConfig'));
      return;
    }
    setFetchingModels(true);
    try {
      const models = canUseStoredKey && activeProvider
        ? await fetchModels(activeProvider.id)
        : await fetchModelsForProvider({
          provider_type: providerForm.provider_type,
          base_url: baseUrl,
          image_generation_url: providerForm.image_generation_url.trim() || null,
          image_edit_url: providerForm.image_edit_url.trim() || null,
          api_key: apiKey,
          extra_body: extraBody,
          proxy_url: providerForm.proxy_url,
        });
      changeProviderForm((current) => ({
        ...current,
        modelsText: models.join('\n'),
        modelConfigs: syncModelConfigs(models, current.modelConfigs, current.provider_type),
      }));
      toast.success(t('notification.modelsLoaded', { count: models.length }));
    } catch (cause) {
      toast.error(userErrorMessage(cause, {
        summary: t('model.loadFailed'),
      }));
    } finally {
      setFetchingModels(false);
    }
  }

  function handleProtocolChange(providerType: ProviderType) {
    changeProviderForm((current) => {
      const currentDefault = protocolPresetByType[current.provider_type].defaultBaseUrl;
      const nextDefault = protocolPresetByType[providerType].defaultBaseUrl;
      return {
        ...current,
        provider_type: providerType,
        base_url: !current.base_url.trim() || current.base_url === currentDefault
          ? nextDefault
          : current.base_url,
      };
    });
  }

  function handleModelsTextChange(modelsText: string) {
    changeProviderForm((current) => ({
      ...current,
      modelsText,
      modelConfigs: syncModelConfigs(parseModels(modelsText), current.modelConfigs, current.provider_type),
    }));
  }

  function patchModelConfig(modelId: string, patch: Partial<ModelConfig>) {
    changeProviderForm((current) => ({
      ...current,
      modelConfigs: current.modelConfigs.map((config) => (
        config.model_id === modelId ? { ...config, ...patch } : config
      )),
    }));
  }

  function handleExtraBodyChange(nextValue: string) {
    changeProviderForm((current) => ({ ...current, extraBodyText: nextValue }));
    if (nextValue.trim()) {
      setAdvancedOpen(true);
    }
  }

  return (
    <>
      <PanelShell
        className="settings-panel"
        sidebar={(
          <div className="context-pane settings-nav">
            <PaneHeader
              className="mobile-pane-header"
              title={t('settings.areaTitle')}
            />
            <div className="list-stack">
              {(['general', 'connections'] as const).map((group) => (
                <section key={group} className="settings-nav-group">
                  <h3>{t(group === 'general' ? 'workspace.general' : 'workspace.connections')}</h3>
                  {settingsNavigation.filter(({ key }) => (key === 'runtime' || key === 'agent') === (group === 'general')).map(({ key, title, summary, icon: Icon }) => (
                    <ListItem
                      key={key}
                      type="button"
                      active={activeSection === key}
                      aria-current={activeSection === key ? 'page' : undefined}
                      title={t(title)}
                      subtitle={t(summary)}
                      leading={<Icon size={18} />}
                      onClick={() => changeSection(key)}
                    />
                  ))}
                </section>
              ))}
            </div>
          </div>
        )}
        main={(
          <div className={`main-pane config-main settings-${activeSection}${activeSection === 'proxies' ? ' ip-proxy-main' : ''}`}>
          <PaneHeader
            variant="page"
            leading={<Button className="main-back-button" variant="ghost" type="button" onClick={onBackToList} icon={<ArrowLeft size={17} />}>{t('common.back')}</Button>}

            title={activeSection === 'runtime'
              ? t('settings.title')
              : activeSection === 'agent'
                ? t('settings.agentTitle')
                : activeSection === 'channels' ? t('channels.title')
                : activeSection === 'providers' ? (
                  <span className="provider-page-title">
                    {t('provider.title')}
                    {providers.length > 0 && (
                      <span className="mini-status-badge provider-title-count">
                        {t('provider.configuredCount', { count: providers.length })}
                      </span>
                    )}
                  </span>
                ) : (
                  <span className="provider-page-title">
                    {t('ipProxy.title')}
                    <span className="mini-status-badge provider-title-count">
                      {t('ipProxy.configuredCount', { count: proxyCount })}
                    </span>
                  </span>
                )}
            description={activeSection === 'runtime'
              ? t('settings.description')
              : activeSection === 'agent'
                ? t('settings.agentDescription')
                : activeSection === 'providers'
                  ? SubscriptionPage ? t('provider.subscriptionHint') : t(activeProvider ? 'provider.description' : 'workspace.providerHint')
                  : activeSection === 'channels' ? t('channels.description')
                  : t('ipProxy.description')}
            actions={activeSection === 'providers'
              ? activeProvider && !SubscriptionPage
                ? <AutoSaveIndicator status={providerAutoSaveStatus} t={t} onRetry={retryProviderSaveNow} />
                : undefined
              : (activeSection === 'proxies' || activeSection === 'channels')
                ? undefined
                : <AutoSaveIndicator
                  status={activeSection === 'agent' && toolDefaultsAutoSaveStatus !== 'idle'
                    ? toolDefaultsAutoSaveStatus
                    : autoSaveStatus}
                  t={t}
                  onRetry={activeSection === 'agent' ? retryAgentSettingsSaveNow : retryRuntimeSaveNow}
                />}
          />

          {activeSection === 'runtime' ? (
            <RuntimeSection settingsForm={settingsForm} onPatch={patchRuntimeSettings} />
          ) : activeSection === 'agent' ? (
            <AgentSection
              settingsForm={settingsForm}
              providers={providers}
              onPatch={patchRuntimeSettings}
              maxLlmIterations={toolDefaults?.max_llm_iterations ?? 99}
              maxLlmIterationsLoading={toolDefaultsLoading || !toolDefaultsReady}
              maxLlmIterationsError={toolDefaultsLoadError}
              onMaxLlmIterationsChange={patchToolLoopIterations}
              onRetryMaxLlmIterations={() => setToolDefaultsRequestKey((current) => current + 1)}
            />
          ) : activeSection === 'channels' ? (
            <Suspense fallback={<p role="status">{t('sidebar.loading')}</p>}><ChannelSettings onCreateGroup={onCreateGroup} /></Suspense>
          ) : activeSection === 'proxies' ? (
            <Suspense fallback={<p role="status">{t('sidebar.loading')}</p>}><IpProxySettings onCountChange={setProxyCount} /></Suspense>
          ) : (
            <div className="provider-page">
              <div className="form-card provider-picker-bar">
                {providers.length > 0 ? (
                <FormField label={t('provider.currentProvider')} htmlFor="provider-picker">
                  <select
                    id="provider-picker"
                    value={activeProviderId}
                    onChange={(event) => handleProviderChange(event.target.value)}
                  >
                    {!activeProvider ? (
                      <option value="">{t('provider.newTitle')}</option>
                    ) : null}
                    {sortByName(providers).map((provider) => (
                      <option key={provider.id} value={provider.id}>
                        {provider.name}
                      </option>
                    ))}
                  </select>
                </FormField>
                ) : (
                  <div className="provider-welcome">
                    <strong>{t(SubscriptionPage ? 'provider.subscription' : 'workspace.selectTemplate')}</strong>
                    <p>{t(SubscriptionPage ? selectedProviderTemplate.labelKey : 'workspace.templatesHint')}</p>
                  </div>
                )}
                <div className="provider-picker-actions">
                  <Button
                    variant="secondary"
                    type="button"
                    onClick={() => {
                      setProviderTemplateDialogOpen(true);
                    }}
                    icon={activeProvider ? <Plus size={16} /> : <LayoutTemplate size={16} />}
                    disabled={isSubmittingProvider}
                  >
                    {t(activeProvider ? 'provider.create' : 'workspace.template')}
                  </Button>
                  {activeProvider ? (
                    <Button
                      variant="danger"
                      type="button"
                      disabled={isSubmittingProvider}
                      onClick={handleDeleteProvider}
                      icon={<Trash2 size={16} />}
                    >
                      {t('common.delete')}
                    </Button>
                  ) : null}
                </div>
              </div>

              {SubscriptionPage ? (
                <SubscriptionPage
                  provider={activeProvider}
                  ipProxies={ipProxies}
                  isLoadingIpProxies={isLoadingIpProxies}
                  onOpenIpProxies={() => changeSection('proxies')}
                  onCreate={async (payload) => {
                    const created = await onProviderAdd(payload);
                    clearNewProviderDraft();
                    return created;
                  }}
                  onUpdate={onProviderEdit}
                />
              ) : (
                <ProviderEditorForm
                  key={activeProvider?.id ?? "new"}
                  providerForm={providerForm}
                  activeProvider={activeProvider}
                  isSubmittingProvider={isSubmittingProvider}
                  fetchingModels={fetchingModels}
                  showApiKey={showApiKey}
                  advancedOpen={advancedOpen}
                  providerConnectionLocked={providerConnectionLocked}
                  ipProxies={ipProxies}
                  onSubmit={handleProviderSubmit}
                  onToggleShowApiKey={() => setShowApiKey((visible) => !visible)}
                  onAdvancedOpenChange={setAdvancedOpen}
                  onNameChange={(name) => changeProviderForm((current) => ({ ...current, name }))}
                  onProtocolChange={handleProtocolChange}
                  onBaseUrlChange={(base_url) => changeProviderForm((current) => ({ ...current, base_url }))}
                  onImageGenerationUrlChange={(image_generation_url) => changeProviderForm((current) => ({ ...current, image_generation_url }))}
                  onImageEditUrlChange={(image_edit_url) => changeProviderForm((current) => ({ ...current, image_edit_url }))}
                  onApiKeysChange={(apiKeys) => changeProviderForm((current) => ({ ...current, apiKeys }))}
                  onApiKeyLabelsChange={(apiKeyLabels) => changeProviderForm((current) => ({ ...current, apiKeyLabels }))}
                  onNewKeyTextChange={(newKeyText) => changeProviderForm((current) => ({ ...current, newKeyText }))}
                  onAppendApiKeys={(raw) => changeProviderForm((current) => commitPendingApiKeys({ ...current, newKeyText: raw }))}
                  onKeyStrategyChange={(key_strategy) => changeProviderForm((current) => ({ ...current, key_strategy }))}
                  onModelsTextChange={handleModelsTextChange}
                  onPatchModelConfig={patchModelConfig}
                  onExtraBodyChange={handleExtraBodyChange}
                  onFetchModels={handleFetchModels}
                  onOpenProxyPicker={() => setProviderProxyPickerOpen(true)}
                />
              )}
            </div>
          )}
          </div>
        )}
      />
      <ProviderTemplateDialog
        open={providerTemplateDialogOpen}
        onClose={() => setProviderTemplateDialogOpen(false)}
        onSelect={handleProviderTemplateSelect}
      />
      {providerProxyPickerOpen ? (
        <ProxyPickerDialog
          value={providerForm.proxy_url}
          ipProxies={ipProxies}
          isLoading={isLoadingIpProxies}
          onSelect={(url) => {
            changeProviderForm((current) => ({ ...current, proxy_url: url }));
            setProviderProxyPickerOpen(false);
          }}
          onClose={() => setProviderProxyPickerOpen(false)}
          onOpenIpProxies={() => {
            setProviderProxyPickerOpen(false);
            setActiveSection('proxies');
            onOpenMain();
          }}
        />
      ) : null}
    </>
  );
}
