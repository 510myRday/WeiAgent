import { ToolOptions } from '../tools/ToolOptions';
import { useEffect, useRef, useState } from 'react';
import { AlertCircle, CircleCheck, CircleOff, ExternalLink, FolderOpen, FolderPlus, Link2, RefreshCw, ShieldCheck, SlidersHorizontal, Unplug } from 'lucide-react';
import { CodingAgentIcon } from '../tools/builtinToolIcons';
import type {
  AgentToolsConfig,
  AgentToolsOverrides,
  AgentToolsSettings,
  CodingAgentCapabilities,
  CodingAgentRuntimeStatus,
  CodingAgentToolOverrides,
  McpAuthState,
  McpServer,
} from '../../toolTypes';
import {
  connectCodingAgent,
  createCodingAgentProject,
  getMcpAuthState,
  readCodingReadiness,
  pickDirectory,
  readAgentToolsConfig,
  readCodingAgentConnection,
  readToolDefaults,
  reauthorizeMcpServer,
  refreshMcpServer,
  updateAgentToolsConfig,
  updateMcpServerEnabled,
  updateToolDefaults,
} from '../../api';
import { useI18n } from '../../i18n';
import { formatDateTime } from '../../utils/format';
import { CodingModelOptions } from '../chat/CodingModelOptions';
import { CodingModelSelect } from '../chat/CodingModelSelect';
import { CodingAgentFunctions } from './CodingAgentFunctions';
import { CodingAgentRuntime, openT3 } from './CodingAgentRuntime';
import { usePolling } from '../../hooks/usePolling';
import { writeSessionValue } from '../../hooks/useSessionState';
import { DelegationCard } from '../chat/CodingDelegation';
import { useDelegations } from '../chat/useDelegations';
import { AutoSaveIndicator, Button, InheritToggle } from '../../components/ui';
import { mergeToolsConfig } from './web-search/utils';

const DEFAULT_T3_URL = 'http://127.0.0.1:3773/mcp';
const MIN_TIMEOUT_SECONDS = 60;
const MAX_TIMEOUT_SECONDS = 3600;
type CodingAgentOverrideField = keyof CodingAgentToolOverrides;

interface CodingAgentToolSettingsProps {
  scope: 'defaults' | 'agent';
  agentId?: string;
  onBack?: () => void;
}

export function CodingAgentToolSettings({
  scope,
  agentId,
  onBack,
}: CodingAgentToolSettingsProps) {
  const { t, locale } = useI18n();
  const [config, setConfig] = useState<AgentToolsConfig | null>(null);
  const [settings, setSettings] = useState<AgentToolsSettings | null>(null);
  const [servers, setServers] = useState<McpServer[]>([]);
  const [authState, setAuthState] = useState<McpAuthState | null>(null);
  const [capabilities, setCapabilities] = useState<CodingAgentCapabilities | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const savingRef = useRef(false);
  const [connecting, setConnecting] = useState(false);
  const [authorizing, setAuthorizing] = useState(false);
  const [loadingCapabilities, setLoadingCapabilities] = useState(false);
  const [error, setError] = useState('');
  const [capabilitiesError, setCapabilitiesError] = useState('');
  const [connectionUrl, setConnectionUrl] = useState(DEFAULT_T3_URL);
  const [loadAttempt, setLoadAttempt] = useState(0);
  const [capabilitiesAttempt, setCapabilitiesAttempt] = useState(0);
  const [timeoutInput, setTimeoutInput] = useState('900');
  const [connectionAction, setConnectionAction] = useState('');
  const [runtime, setRuntime] = useState<CodingAgentRuntimeStatus | null>(null);
  const [projectOpen, setProjectOpen] = useState(false);
  const [recentOpen, setRecentOpen] = useState(false);
  const recent = useDelegations(undefined, recentOpen && scope === 'defaults');
  const [resolved, setResolved] = useState(false);
  const form = useRef<HTMLDivElement>(null);
  const setupRef = useRef<() => void>(null);
  function setupRuntime() {
    reveal('.coding-agent-runtime-card');
    if (runtime?.t3_code.installed || (runtime?.supported && runtime?.t3_code.install_supported)) setupRef.current?.();
  }
  function reveal(selector: string) {
    const target = form.current?.querySelector<HTMLDetailsElement>(selector);
    if (target) {
      target.open = true;
      target.querySelector('summary')?.focus();
      target.scrollIntoView({ block: 'nearest' });
    }
  }
  const [projectTitle, setProjectTitle] = useState('');
  const [projectWorkspace, setProjectWorkspace] = useState('');
  const [creatingProject, setCreatingProject] = useState(false);
  const [projectNotice, setProjectNotice] = useState('');
  const latestConfig = useRef(config);
  const latestSettings = useRef(settings);
  const identity = `${scope}:${agentId ?? ''}`;
  const activeIdentity = useRef(identity);
  useEffect(() => {
    activeIdentity.current = identity;
    return () => { activeIdentity.current = ''; };
  }, [identity]);
  useEffect(() => { latestConfig.current = config; }, [config]);
  useEffect(() => { latestSettings.current = settings; }, [settings]);


  const effective = scope === 'defaults' ? config?.coding_agent : settings?.effective.coding_agent;
  const overrides = settings?.overrides.coding_agent;
  const serverId = effective?.mcp_server_id ?? null;
  const activeServer = servers.find((server) => server.id === serverId);
  const enabledInherited = scope === 'agent' && overrides?.enabled === undefined;
  const connectionInherited = scope === 'agent' && overrides?.mcp_server_id === undefined;
  const projectInherited = scope === 'agent' && overrides?.project_id === undefined;
  const providerInherited = scope === 'agent' && overrides?.provider_instance_id === undefined;
  const modelInherited = scope === 'agent' && overrides?.model === undefined;
  const runtimeInherited = scope === 'agent'
    && overrides?.runtime_mode === undefined
    && overrides?.allow_full_access === undefined;
  const timeoutInherited = scope === 'agent' && overrides?.timeout_seconds === undefined;
  const runnable = capabilities?.providers.filter(p => !p.constraints?.length && p.models.length) ?? [];
  const selectedProvider = capabilities?.providers.find(p => p.provider_instance_id ===
    (effective?.provider_instance_id ?? capabilities.inherited_provider_instance_id ?? (runnable.length === 1 ? runnable[0].provider_instance_id : undefined)));
  const availableModels = selectedProvider?.models ?? [];
  const activeModel = effective?.model ?? (selectedProvider?.provider_instance_id === capabilities?.inherited_provider_instance_id ? capabilities?.inherited_model : null)
    ?? (availableModels.length === 1 && !selectedProvider?.omitted_models ? availableModels[0].id : undefined);
  const model = availableModels.find(m => m.id === activeModel);
  const timeoutValid = Number.isInteger(Number(timeoutInput))
    && Number(timeoutInput) >= MIN_TIMEOUT_SECONDS
    && Number(timeoutInput) <= MAX_TIMEOUT_SECONDS;

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setConfig(null);
    setSettings(null);
    setError('');
    const configRequest = scope === 'defaults'
      ? readToolDefaults().then((value) => {
        if (!cancelled) setConfig(value);
        return value.coding_agent.mcp_server_id;
      })
      : agentId
        ? readAgentToolsConfig(agentId).then((value) => {
          if (!cancelled) setSettings(value);
          return value.effective.coding_agent.mcp_server_id;
        })
        : Promise.reject(new Error(t('tools.codingAgent.agentRequired')));
    configRequest.then((id) => readCodingAgentConnection(id))
      .then((connection) => {
        if (!cancelled) setServers(connection ? [connection.server] : []);
      })
      .catch((requestError: unknown) => {
        if (!cancelled) setError(requestError instanceof Error ? requestError.message : t('tools.codingAgent.loadFailed'));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => { cancelled = true; };
  }, [agentId, loadAttempt, scope, t]);

  useEffect(() => {
    if (!serverId) {
      setResolved(false);
      setCapabilities(null);
      setCapabilitiesError('');
      setLoadingCapabilities(false);
      return;
    }
    let cancelled = false;
    if (saving) return;
    setLoadingCapabilities(true);
    setCapabilitiesError('');
    void readCodingReadiness(agentId)
      .then(result => {
        if (!cancelled) {
          setCapabilities(result.capabilities ?? null);
          setCapabilitiesError(result.next === 'refresh' || result.next === 'connect' ? result.error ?? '' : '');
          setResolved(Boolean(result.resolved));
        }
      })
      .catch((requestError: unknown) => {
        if (!cancelled) {
          setCapabilities(null);
          setCapabilitiesError(requestError instanceof Error
            ? requestError.message
            : t('tools.codingAgent.capabilitiesFailed'));
        }
      })
      .finally(() => {
        if (!cancelled) setLoadingCapabilities(false);
      });
    return () => { cancelled = true; };
  }, [agentId, capabilitiesAttempt, serverId, effective?.project_id, effective?.model, effective?.provider_instance_id, effective?.runtime_mode, effective?.model_options, saving, t]);

  useEffect(() => {
    if (!serverId) {
      setAuthState(null);
      return;
    }
    let cancelled = false;
    getMcpAuthState(serverId).then((value) => {
      if (!cancelled) setAuthState(value);
    }).catch(() => {
      if (!cancelled) setAuthState(null);
    });
    return () => { cancelled = true; };
  }, [serverId]);

  useEffect(() => {
    if (activeServer && activeServer.transport.type !== 'stdio') {
      setConnectionUrl(activeServer.transport.url || DEFAULT_T3_URL);
    }
  }, [activeServer]);

  useEffect(() => {
    if (effective?.timeout_seconds) setTimeoutInput(String(effective.timeout_seconds));
  }, [effective?.timeout_seconds]);

  usePolling(async () => {
    if (!serverId) return;
    const connection = await readCodingAgentConnection(serverId);
    if (connection && activeIdentity.current === identity) {
      setAuthState(connection.auth);
      setServers([connection.server]);
      if (connection.server.status === 'ready') setCapabilitiesAttempt(n => n + 1);
    }
  }, 2500, Boolean(serverId && (activeServer?.status === 'connecting' || ['browser_opened', 'waiting_callback', 'auth_pending'].includes(authState?.status ?? ''))), false);

  async function persist(nextConfig: AgentToolsConfig | null, nextSettings: AgentToolsSettings | null) {
    if (savingRef.current || activeIdentity.current !== identity) return;
    savingRef.current = true;
    const previousConfig = latestConfig.current;
    const previousSettings = latestSettings.current;
    setSaving(true);
    setError('');
    try {
      if (scope === 'defaults' && nextConfig) {
        const saved = await updateToolDefaults(nextConfig);
        if (activeIdentity.current === identity) setConfig(saved);
      } else if (agentId && nextSettings) {
        const saved = await updateAgentToolsConfig(agentId, nextSettings.overrides);
        if (activeIdentity.current === identity) setSettings(saved);
      }
    } catch (saveError) {
      if (activeIdentity.current !== identity) return;
      setConfig(previousConfig);
      setSettings(previousSettings);
      setError(saveError instanceof Error ? saveError.message : t('tools.codingAgent.saveFailed'));
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  function updateCoding(patch: Partial<AgentToolsConfig['coding_agent']>) {
    if (!effective || savingRef.current || activeIdentity.current !== identity) return;
    const currentConfig = latestConfig.current;
    const currentSettings = latestSettings.current;
    if (scope === 'defaults' && currentConfig) {
      const next = {
        ...currentConfig,
        coding_agent: { ...currentConfig.coding_agent, ...patch },
      };
      setConfig(next);
      void persist(next, null);
      return;
    }
    if (!currentSettings) return;
    const nextOverrides: AgentToolsOverrides = {
      ...currentSettings.overrides,
      coding_agent: { ...currentSettings.overrides.coding_agent, ...patch },
    };
    const nextSettings = {
      ...currentSettings,
      overrides: nextOverrides,
      effective: mergeToolsConfig(currentSettings.defaults, nextOverrides),
    };
    setSettings(nextSettings);
    void persist(null, nextSettings);
  }

  function setInherited(fields: CodingAgentOverrideField[], inherited: boolean) {
    if (!settings || !effective || scope !== 'agent' || savingRef.current) return;
    const coding = { ...settings.overrides.coding_agent };
    for (const field of fields) {
      if (inherited) delete coding[field];
      else Object.assign(coding, { [field]: effective[field] ?? (field === 'model_options' ? {} : null) });
    }
    const overrides = { ...settings.overrides, coding_agent: coding };
    const next = { ...settings, overrides, effective: mergeToolsConfig(settings.defaults, overrides) };
    setSettings(next);
    void persist(null, next);
  }

  async function handleConnect() {
    if (!effective || connecting || saving) return;
    setConnecting(true);
    setError('');
    try {
      const connection = await connectCodingAgent(connectionUrl, serverId);
      if (activeIdentity.current !== identity) return;
      setServers((current) => {
        const existing = current.find((server) => server.id === connection.server.id);
        return existing
          ? current.map((server) => server.id === connection.server.id ? connection.server : server)
          : [...current, connection.server];
      });
      setAuthState(connection.auth);
      setCapabilitiesAttempt((value) => value + 1);
      updateCoding({ mcp_server_id: connection.server.id, enabled: true });
      if (connection.server.status === 'ready') {
        setError('');
      } else if (connection.server.last_error) {
        setError(connection.server.last_error);
      }
    } catch (connectError) {
      if (activeIdentity.current !== identity) return;
      setError(connectError instanceof Error ? connectError.message : t('tools.codingAgent.connectFailed'));
    } finally {
      setConnecting(false);
    }
  }

  async function handleAuthorize() {
    if (!activeServer || authorizing) return;
    setAuthorizing(true);
    setError('');
    try {
      setAuthState(await reauthorizeMcpServer(activeServer.id));
      const connection = await readCodingAgentConnection(serverId);
      if (connection) setServers([connection.server]);
      setCapabilitiesAttempt((value) => value + 1);
    } catch (authorizeError) {
      setError(authorizeError instanceof Error ? authorizeError.message : t('tools.mcp.authFailed'));
    } finally {
      setAuthorizing(false);
    }
  }

  async function handleToggleConnection() {
    if (!activeServer || connectionAction) return;
    const nextEnabled = !activeServer.enabled;
    if (!nextEnabled && !window.confirm(t('tools.codingAgent.disconnectConfirm'))) return;
    setConnectionAction('toggle');
    setError('');
    try {
      const updated = await updateMcpServerEnabled(activeServer.id, nextEnabled);
      setServers((current) => current.map((server) => (
        server.id === updated.id ? updated : server
      )));
      setCapabilitiesAttempt((value) => value + 1);
      if (nextEnabled) {
        getMcpAuthState(updated.id).then(setAuthState).catch(() => setAuthState(null));
      } else {
        setAuthState(null);
      }
    } catch (actionError) {
      setError(actionError instanceof Error ? actionError.message : t('tools.codingAgent.connectionActionFailed'));
    } finally {
      setConnectionAction('');
    }
  }

  async function handleRefreshConnection() {
    if (!activeServer || connectionAction) return;
    setConnectionAction('refresh');
    setError('');
    try {
      const updated = await refreshMcpServer(activeServer.id);
      setServers((current) => current.map((server) => (
        server.id === updated.id ? updated : server
      )));
      setCapabilitiesAttempt((value) => value + 1);
      setAuthState(await getMcpAuthState(updated.id));
    } catch (actionError) {
      setError(actionError instanceof Error ? actionError.message : t('tools.codingAgent.connectionActionFailed'));
    } finally {
      setConnectionAction('');
    }
  }

  async function handleBrowseWorkspace() {
    try {
      const selection = await pickDirectory(projectWorkspace.trim() || undefined);
      if (selection.path) {
        setProjectWorkspace(selection.path);
        if (!projectTitle) setProjectTitle(selection.path.split(/[\\/]/).filter(Boolean).pop() ?? '');
      }
    } catch (browseError) {
      setProjectNotice(browseError instanceof Error
        ? browseError.message
        : t('tools.codingAgent.projectCreateFailed'));
    }
  }

  async function handleCreateProject() {
    if (!activeServer || creatingProject) return;
    const title = projectTitle.trim();
    const workspace = projectWorkspace.trim();
    if (!title || !workspace) return;
    setCreatingProject(true);
    setProjectNotice('');
    try {
      const next = await createCodingAgentProject(activeServer.id, title, workspace);
      setCapabilities(next);
      const created = next.projects.find((project) => (
        project.title === title && project.workspace_root === workspace
      ));
      if (created) updateCoding({ project_id: created.id });
      setProjectTitle('');
      setProjectWorkspace('');
      setProjectNotice(t('tools.codingAgent.projectCreated'));
      setProjectOpen(false);
    } catch (createError) {
      setProjectNotice(createError instanceof Error
        ? createError.message
        : t('tools.codingAgent.projectCreateFailed'));
    } finally {
      setCreatingProject(false);
    }
  }

  if (loading || !effective) {
    return (
      <div className="terminal-loading-state">
        {loading ? <div className="loading-spinner" /> : null}
        {loading ? <p>{t('tools.codingAgent.loading')}</p> : <p role="alert">{error || t('tools.codingAgent.loadFailed')}</p>}
        {!loading ? <Button variant="secondary" type="button" onClick={() => setLoadAttempt((value) => value + 1)} icon={<RefreshCw size={15} />}>{t('common.retry')}</Button> : null}
      </div>
    );
  }

  const modelOptions = (group: 'reasoning' | 'advanced') => model && (
    <CodingModelOptions model={model} group={group} values={effective.model_options}
      disabled={saving || modelInherited || loadingCapabilities}
      onChange={model_options => updateCoding({ model_options, model: model.id, provider_instance_id: selectedProvider?.provider_instance_id })} />
  );
  const permits = (mode: string) => !selectedProvider?.runtime_modes.length || selectedProvider.runtime_modes.includes(mode);
  const fullAccessAvailable = effective.allow_full_access && permits('full-access') && (!capabilities?.runtime_mode || capabilities.runtime_mode === 'full-access');
  const t3 = runtime?.t3_code;
  const running = scope === 'agent' || Boolean(t3?.running) || (serverId && connectionUrl !== DEFAULT_T3_URL);
  const setup = !running || !serverId || !activeServer?.enabled || activeServer.status !== 'ready';
  const authNeedsAttention = ['auth_pending', 'browser_opened', 'waiting_callback', 'auth_timeout', 'auth_failed'].includes(authState?.status ?? '');
  const ready = !setup && !authNeedsAttention && resolved && !loadingCapabilities && effective.enabled && !capabilitiesError;
  const status = !running ? t(!t3 ? 'tools.codingAgent.runtimeRefreshing' : !t3.installed ? 'tools.codingAgent.runtimeNotInstalled' : 'tools.codingAgent.runtimeStopped')
    : authNeedsAttention ? t('tools.codingAgent.runtimeStepAuthorized')
    : setup ? t('tools.codingAgent.runtimeStepConnected') : !effective.enabled ? t('tools.codingAgent.disabled')
    : loadingCapabilities ? t('tools.codingAgent.capabilitiesLoading') : ready ? t('tools.codingAgent.ready')
    : !runnable.length ? t('tools.codingAgent.noProvider') : t('tools.codingAgent.select');
  const globalSettings = () => {
    writeSessionValue('active-tool', { kind: 'builtin', key: 'coding_agent' });
    window.location.hash = 'page=tools&view=main';
  };

  return (
    <ToolOptions
      agent={scope === 'agent'}
      title={t('tools.codingAgent.agentConfigTitle')}
      description={t('tools.codingAgent.agentConfigDesc')}
      onBack={onBack}
      backDisabled={saving}
      actions={<AutoSaveIndicator status={saving ? 'saving' : error ? 'error' : timeoutValid ? 'idle' : 'invalid'} t={t} />}
    >
      <div ref={form} className="tool-settings-form coding-agent-settings-form">
        <section className="settings-card basic-settings-card coding-agent-execution-card">
          <div className="coding-status">
            <span className={ready ? 'is-ready' : ''} role="status">{ready ? <CircleCheck size={17} /> : <CircleOff size={17} />}{status}</span>
            {ready && <span>{selectedProvider?.display_name || selectedProvider?.provider_instance_id} · {model?.label || model?.id}</span>}
            <div className="coding-actions">
              {scope === 'agent' ? <Button type="button" size="sm" variant="ghost" onClick={globalSettings}>{t('tools.codingAgent.openSettings')}</Button>
                : !running ? <Button type="button" size="sm" disabled={runtime?.operation?.in_progress} onClick={setupRuntime}>{t(!t3 || (!t3.installed && !t3.install_supported) ? 'tools.codingAgent.setup' : t3.installed ? 'tools.codingAgent.runtimeStart' : 'tools.codingAgent.runtimeInstall')}</Button>
                : !serverId ? <Button type="button" size="sm" onClick={() => void handleConnect()} disabled={connecting || saving}>{t('tools.codingAgent.connect')}</Button>
                : authNeedsAttention ? <Button type="button" size="sm" onClick={() => void handleAuthorize()} disabled={authorizing}>{t('tools.mcp.reauthorize')}</Button>
                : setup ? <Button type="button" size="sm" onClick={() => void (activeServer?.enabled ? handleRefreshConnection() : handleToggleConnection())}>{t('tools.codingAgent.reconnect')}</Button>
                : !runnable.length && !loadingCapabilities ? <Button type="button" size="sm" onClick={() => reveal('.coding-agent-providers-card')}>{t('tools.codingAgent.manage')}</Button>
                : <Button type="button" size="sm" variant="secondary" icon={<ExternalLink size={14} />} onClick={() => openT3(t3?.web_url ?? '')}>{t('tools.codingAgent.runtimeOpen')}</Button>}
            </div>
          </div>
          <div className="card-body">
            <div className="setting-row coding-enable">
              <div className="setting-info">
                <label>{t('tools.codingAgent.enabled')}</label>
                <p className="setting-desc">{t('tools.codingAgent.enabledDesc')}</p>
              </div>
              {scope === 'agent' ? <InheritToggle inherited={enabledInherited} disabled={saving} onChange={(inherited) => setInherited(['enabled'], inherited)} label={t('tools.terminal.inheritDefault')} /> : null}
              <label className={`toggle-switch${enabledInherited ? ' is-disabled' : ''}`} title={effective.enabled ? t('tools.enabled') : t('tools.disabled')}>
                <input
                  type="checkbox"
                  aria-label={t('tools.codingAgent.enabled')}
                  checked={effective.enabled}
                  disabled={saving || enabledInherited || (!effective.mcp_server_id && scope === 'agent')}
                  onChange={(event) => { if (event.target.checked && !serverId) { if (running) void handleConnect(); else setupRuntime(); } else updateCoding({ enabled: event.target.checked }); }}
                />
                <span className="toggle-slider" />
              </label>
            </div>

            {error && <p className="error-text" role="alert">{error}</p>}
            <div className="coding-heading">
              <h3>{t('tools.codingAgent.execution')}</h3>
              {scope === 'defaults' && <AutoSaveIndicator status={saving ? 'saving' : error ? 'error' : timeoutValid ? 'idle' : 'invalid'} t={t} />}
              <Button type="button" size="sm" variant="ghost" icon={<RefreshCw size={14} />} disabled={!serverId || loadingCapabilities} onClick={() => setCapabilitiesAttempt(n => n + 1)}>{t('tools.codingAgent.refreshModels')}</Button>
            </div>
            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-project">{t('tools.codingAgent.project')}</label>
                <p className="setting-desc">{t('tools.codingAgent.projectDesc')}</p>
              </div>
              {scope === 'agent' ? <InheritToggle inherited={projectInherited} disabled={saving} onChange={(inherit) => setInherited(['project_id'], inherit)} label={t('tools.terminal.inheritDefault')} /> : null}
              <div className="coding-project">
              <select
                id="coding-agent-project"
                value={effective.project_id ?? ''}
                disabled={saving || projectInherited || loadingCapabilities || !effective.mcp_server_id}
                onChange={(event) => updateCoding({ project_id: event.target.value || null })}
              >
                <option value="">{t('tools.codingAgent.autoProject')}</option>
                {effective.project_id && !capabilities?.projects.some((project) => project.id === effective.project_id) ? <option value={effective.project_id}>{effective.project_id}</option> : null}
                {capabilities?.projects.map((project) => <option key={project.id} value={project.id}>{project.title}</option>)}
              </select>
              {scope === 'defaults' && <Button type="button" variant="secondary" aria-expanded={projectOpen} aria-label={t('tools.codingAgent.projectAdd')} title={t('tools.codingAgent.projectAdd')} icon={<FolderPlus size={16} />} disabled={setup} onClick={() => setProjectOpen(!projectOpen)} />}
              </div>
            </div>

            {projectOpen && <div>
                <div className="coding-agent-project-form">
                  <label className="coding-agent-field">
                    <span>{t('tools.codingAgent.projectTitleLabel')}</span>
                    <input
                      value={projectTitle}
                      disabled={!activeServer || creatingProject}
                      placeholder={t('tools.codingAgent.projectTitlePlaceholder')}
                      onChange={(event) => setProjectTitle(event.target.value)}
                    />
                  </label>
                  <label className="coding-agent-field coding-agent-field-wide">
                    <span>{t('tools.codingAgent.projectWorkspaceLabel')}</span>
                    <div className="coding-agent-path-input">
                      <input
                        value={projectWorkspace}
                        disabled={!activeServer || creatingProject}
                        placeholder={t('tools.codingAgent.projectWorkspacePlaceholder')}
                        onChange={(event) => setProjectWorkspace(event.target.value)}
                      />
                      <Button
                        type="button"
                        variant="ghost"
                        size="sm"
                        onClick={() => void handleBrowseWorkspace()}
                        disabled={!activeServer || creatingProject}
                        icon={<FolderOpen size={14} />}
                      >
                        {t('tools.codingAgent.projectBrowse')}
                      </Button>
                    </div>
                  </label>
                  <Button
                    type="button"
                    onClick={() => void handleCreateProject()}
                    disabled={!activeServer || creatingProject || !projectTitle.trim() || !projectWorkspace.trim()}
                    icon={creatingProject ? <RefreshCw size={14} className="is-spinning" /> : <FolderPlus size={14} />}
                  >
                    {creatingProject ? t('tools.codingAgent.projectCreating') : t('tools.codingAgent.projectCreate')}
                  </Button>
                </div>
                <p className="coding-agent-provider-note">{t('tools.codingAgent.projectCreateHint')}</p>
                {projectNotice ? <p className="coding-agent-project-notice" role="status">{projectNotice}</p> : null}

            </div>}
            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-provider">{t('tools.codingAgent.provider')}</label>
                <p className="setting-desc">{t('tools.codingAgent.providerDesc')}</p>
              </div>
              {scope === 'agent' && <InheritToggle inherited={providerInherited} disabled={saving} onChange={inherit => setInherited(inherit ? ['provider_instance_id', 'model', 'model_options'] : ['provider_instance_id'], inherit)} label={t('tools.terminal.inheritDefault')} />}
              <select
                id="coding-agent-provider"
                value={effective.provider_instance_id ?? ''}
                disabled={saving || providerInherited || loadingCapabilities || !effective.mcp_server_id}
                onChange={(event) => {
                  const providerId = event.target.value || null;
                  updateCoding({
                    provider_instance_id: providerId,
                    model: null, model_options: {},
                  });
                }}
              >
                <option value="">{t('tools.codingAgent.autoProvider')}</option>
                {effective.provider_instance_id && !capabilities?.providers.some((provider) => provider.provider_instance_id === effective.provider_instance_id) ? <option value={effective.provider_instance_id}>{effective.provider_instance_id}</option> : null}
                {capabilities?.providers.map((provider) => <option key={provider.provider_instance_id} value={provider.provider_instance_id} disabled={Boolean(provider.constraints?.length || !provider.models.length)}>{provider.display_name || provider.driver_kind || provider.provider_instance_id}{provider.provider_instance_id !== provider.driver_kind ? ' · ' + provider.provider_instance_id : ''}{provider.constraints?.length ? ' · ' + provider.constraints[0] : ''}</option>)}
              </select>
            </div>

            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-model">{t('tools.codingAgent.model')}</label>
                <p className="setting-desc">{t('tools.codingAgent.modelDesc')}</p>
              </div>
              {scope === 'agent' && <InheritToggle inherited={modelInherited} disabled={saving} onChange={inherit => setInherited(['model', 'model_options'], inherit)} label={t('tools.terminal.inheritDefault')} />}
              <CodingModelSelect
                allowAuto
                provider={selectedProvider}
                settingsUrl={capabilities?.providers_url ?? t3?.providers_url}
                value={effective.model ?? ''}
                disabled={saving || modelInherited || loadingCapabilities || !effective.mcp_server_id}
                onSelect={id => updateCoding({
                  model: id || null, model_options: {},
                  ...(id && !effective.provider_instance_id && selectedProvider ? { provider_instance_id: selectedProvider.provider_instance_id } : {}),
                })}
              />
            </div>

            {modelOptions('reasoning')}
            {effective.model && !model && !loadingCapabilities && !selectedProvider?.omitted_models && <p role="alert">{t('tools.codingAgent.stale')}</p>}
            {selectedProvider?.constraints?.length ? <p role="alert">{selectedProvider.constraints.join(' ')}</p> : null}
            {!permits(effective.runtime_mode) || (effective.runtime_mode === 'full-access' && !fullAccessAvailable) ? <p role="alert">{t('tools.codingAgent.blockedMode')}</p> : null}
            {loadingCapabilities ? <p className="muted"><RefreshCw size={14} className="is-spinning" /> {t('tools.codingAgent.capabilitiesLoading')}</p> : null}
            {capabilitiesError ? (
              <div className="terminal-inline-error" role="alert">
                <span>{capabilitiesError}</span>
                <Button variant="secondary" type="button" onClick={() => setCapabilitiesAttempt((value) => value + 1)} icon={<RefreshCw size={15} />}>{t('common.retry')}</Button>
              </div>
            ) : null}

            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-runtime-mode">{t('tools.codingAgent.runtimeMode')}</label>
                <p className="setting-desc">{t('tools.codingAgent.runtimeModeDesc')}</p>
              </div>
              {scope === 'agent' ? <InheritToggle inherited={runtimeInherited} disabled={saving} onChange={(inherit) => setInherited(['runtime_mode', 'allow_full_access'], inherit)} label={t('tools.terminal.inheritDefault')} /> : null}
              <select
                id="coding-agent-runtime-mode"
                value={effective.runtime_mode}
                disabled={saving || runtimeInherited}
                onChange={(event) => updateCoding({ runtime_mode: event.target.value as AgentToolsConfig['coding_agent']['runtime_mode'] })}
              >
                <option value="approval-required">{t('tools.codingAgent.approvalRequired')}</option>
                <option value="full-access" disabled={!fullAccessAvailable}>{t('tools.codingAgent.fullAccess')}</option>
              </select>
            </div>

            {ready && <p className="coding-agent-provider-note">{t('tools.codingAgent.toolHint')}</p>}
            <details className="coding-agent-technical-details">
              <summary>
                <SlidersHorizontal size={16} aria-hidden="true" />
                <strong>{t('tools.codingAgent.advanced')}</strong>
                <span className="show-advanced" aria-hidden="true">{t('workspace.shortShowList')}</span>
                <span className="hide-advanced" aria-hidden="true">{t('workspace.shortHideList')}</span>
              </summary>
              {modelOptions('advanced')}
              <div className="setting-row">
                <div className="setting-info">
                  <label>{t('tools.codingAgent.allowFullAccess')}</label>
                  <p className="setting-desc">{t('tools.codingAgent.allowFullAccessDesc')}</p>
                </div>
                <label className={`toggle-switch${runtimeInherited ? ' is-disabled' : ''}`}>
                  <input
                    type="checkbox"
                    aria-label={t('tools.codingAgent.allowFullAccess')}
                    checked={effective.allow_full_access}
                    disabled={saving || runtimeInherited}
                    onChange={(event) => {
                      if (event.target.checked && !window.confirm(t('tools.codingAgent.accessConfirm'))) return;
                      updateCoding({
                        allow_full_access: event.target.checked,
                        ...(event.target.checked ? {} : { runtime_mode: 'approval-required' as const }),
                      });
                    }}
                  />
                  <span className="toggle-slider" />
                </label>
              </div>

              <div className="setting-row">
                <div className="setting-info">
                  <label htmlFor="coding-agent-timeout">{t('tools.codingAgent.timeout')}</label>
                  <p className="setting-desc">{t('tools.codingAgent.timeoutDesc')}</p>
                </div>
                {scope === 'agent' ? <InheritToggle inherited={timeoutInherited} disabled={saving} onChange={(inherited) => setInherited(['timeout_seconds'], inherited)} label={t('tools.terminal.inheritDefault')} /> : null}
                <div className="timeout-input">
                  <input
                    id="coding-agent-timeout"
                    type="number"
                    min={MIN_TIMEOUT_SECONDS}
                    max={MAX_TIMEOUT_SECONDS}
                    value={timeoutInput}
                    disabled={saving || timeoutInherited}
                    aria-describedby={timeoutValid ? 'coding-agent-seconds' : 'coding-agent-seconds coding-agent-timeout-error'}
                    aria-invalid={!timeoutValid}
                    onChange={(event) => setTimeoutInput(event.target.value)}
                    onBlur={() => {
                      if (timeoutValid && Number(timeoutInput) !== effective.timeout_seconds) {
                        updateCoding({ timeout_seconds: Number(timeoutInput) });
                      }
                    }}
                  />
                  <span className="unit" id="coding-agent-seconds">{t('tools.codingAgent.seconds')}</span>
                </div>
              </div>
              {!timeoutValid && <p id="coding-agent-timeout-error" role="alert">{t('ux.codingAgentTimeoutRange')}</p>}
            </details>
          </div>
        </section>
        {scope === 'agent' && !connectionInherited && <div className="setting-row">
          <span>{t('tools.codingAgent.connection')} · {activeServer?.name}</span>
          <Button variant="ghost" type="button" size="sm" onClick={() => setInherited(['mcp_server_id'], true)}>{t('tools.terminal.inheritDefault')}</Button>
        </div>}
        {scope === 'defaults' && <>
          <CodingAgentRuntime setupRef={setupRef} onStarted={() => {
            if (!serverId) void handleConnect();
          }} onStatus={setRuntime} onRefresh={() => {
            setCapabilitiesAttempt(n => n + 1);
            if (activeServer?.enabled) void handleRefreshConnection();
          }} enabled={effective.enabled} activeServer={activeServer} capabilities={capabilities} authState={authState} />
          <details className="settings-card basic-settings-card coding-agent-connection-card coding-agent-collapsible-card">
            <summary className="coding-agent-card-summary"><Link2 size={17} /><strong>{t('tools.codingAgent.connectionDetails')}</strong></summary>
            <div className="card-body">
            <div className="setting-row coding-agent-connect-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-url">{t('tools.codingAgent.url')}</label>
                <p className="setting-desc">{t('tools.codingAgent.urlDesc')}</p>
              </div>
              <input
                id="coding-agent-url"
                className="coding-agent-url-input"
                value={connectionUrl}
                disabled={connecting || saving}
                onChange={(event) => setConnectionUrl(event.target.value)}
                placeholder={DEFAULT_T3_URL}
              />
              <div className="coding-agent-action-group">
                <Button
                  type="button"
                  onClick={() => void handleConnect()}
                  disabled={connecting || saving}
                  icon={<CodingAgentIcon size={16} />}
                >
                  {connecting ? t('tools.codingAgent.connecting') : t('tools.codingAgent.connect')}
                </Button>
                {activeServer ? (
                  <Button
                    type="button"
                    variant="secondary"
                    onClick={() => void handleAuthorize()}
                    disabled={authorizing || saving || !activeServer.enabled}
                    icon={authorizing ? <RefreshCw size={15} className="is-spinning" /> : <ShieldCheck size={15} />}
                  >
                    {authorizing
                      ? t('tools.codingAgent.connecting')
                      : authNeedsAttention || authState?.status === 'connected'
                        ? t('tools.mcp.reauthorize')
                        : t('tools.codingAgent.loginAuthorize')}
                  </Button>
                ) : null}
              </div>
            </div>
            {activeServer ? (
              <>
                <div className="mcp-summary-grid coding-agent-connection-summary">
                  <div className="mcp-summary-item"><span>{t('tools.codingAgent.server')}</span><strong>{activeServer.name}</strong></div>
                  <div className="mcp-summary-item">
                    <span>{t('tools.codingAgent.auth')}</span>
                    <strong>
                      {authState
                        ? authState.status === 'idle' && activeServer.status === 'ready'
                          ? t('tools.codingAgent.authNotRequired')
                          : t(`tools.mcp.authStatuses.${authState.status}`)
                        : t('tools.mcp.never')}
                    </strong>
                  </div>
                  <div className="mcp-summary-item"><span>{t('tools.codingAgent.connectionState')}</span><strong>{activeServer.enabled ? t('tools.codingAgent.connectionEnabled') : t('tools.codingAgent.connectionDisabled')}</strong></div>
                  <div className="mcp-summary-item"><span>{t('tools.codingAgent.mcpTools')}</span><strong>{activeServer.tools.length}</strong></div>
                </div>
                <div className="coding-connection-sync">
                  <span>{t('tools.codingAgent.lastSync')} · {activeServer.last_synced_at ? formatDateTime(activeServer.last_synced_at, locale) : t('tools.mcp.never')}</span>
                  <div className="coding-agent-action-row">
                    <Button
                      type="button" size="sm"
                      variant="ghost"
                      onClick={() => void handleRefreshConnection()}
                      disabled={connectionAction !== '' || saving || !activeServer.enabled}
                      icon={connectionAction === 'refresh'
                        ? <RefreshCw size={15} className="is-spinning" />
                        : <RefreshCw size={15} />}
                    >
                      {connectionAction === 'refresh'
                        ? t('tools.codingAgent.connectionRefreshing')
                        : t('tools.codingAgent.refreshConnection')}
                    </Button>
                    <Button
                      type="button" size="sm"
                      variant={activeServer.enabled ? 'ghost' : 'secondary'}
                      onClick={() => void handleToggleConnection()}
                      disabled={connectionAction !== '' || saving}
                      icon={connectionAction
                        ? <RefreshCw size={15} className="is-spinning" />
                        : activeServer.enabled
                          ? <Unplug size={15} />
                          : <Link2 size={15} />}
                    >
                      {connectionAction
                        ? t('tools.codingAgent.connectionUpdating')
                        : activeServer.enabled
                          ? t('tools.codingAgent.disconnect')
                          : t('tools.codingAgent.reconnect')}
                    </Button>
                  </div>
                </div>
              </>
            ) : (
              <p className="muted">{t('tools.codingAgent.notConnected')}</p>
            )}
            {activeServer?.last_error ? <p className="mcp-error-line"><AlertCircle size={15} />{activeServer.last_error}</p> : null}
            {authState?.last_error ? <p className="mcp-error-line"><AlertCircle size={15} />{authState.last_error}</p> : null}
            <CodingAgentFunctions tools={activeServer?.tools ?? []} enabled={effective.enabled && Boolean(activeServer?.enabled)} />
            </div>
          </details>
          <details className="settings-card basic-settings-card coding-agent-projects-card coding-agent-collapsible-card" onToggle={event => setRecentOpen(event.currentTarget.open)}>
            <summary className="coding-agent-card-summary"><CodingAgentIcon size={17} /><strong>{t('tools.codingAgent.projectsTitle')}</strong></summary>
            {recent.error && <p role="alert">{recent.error}</p>}
            {recent.jobs.length ? recent.jobs.map(job => <DelegationCard key={job.id} job={job} update={recent.update} />) : <p className="muted">{t('tools.codingAgent.threadsEmpty')}</p>}
          </details>
        </>}
      </div>
    </ToolOptions>
  );
}
