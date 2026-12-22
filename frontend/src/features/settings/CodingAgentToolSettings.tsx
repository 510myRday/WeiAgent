import { useEffect, useRef, useState } from 'react';
import { AlertCircle, ArrowLeft, Bot, CircleCheck, CircleOff, ExternalLink, FolderOpen, FolderPlus, Link2, RefreshCw, ShieldCheck, Square, Unplug } from 'lucide-react';
import type {
  AgentToolsConfig,
  AgentToolsOverrides,
  AgentToolsSettings,
  CodingAgentCapabilities,
  CodingAgentThread,
  CodingAgentToolOverrides,
  McpAuthState,
  McpServer,
} from '../../toolTypes';
import {
  connectCodingAgent,
  createCodingAgentProject,
  getMcpAuthState,
  interruptCodingAgentThread,
  listCodingAgentThreads,
  pickDirectory,
  readAgentToolsConfig,
  readCodingAgentCapabilities,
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
import { CodingAgentRuntime, openT3 } from './CodingAgentRuntime';
import { usePageVisibility } from '../../hooks/usePageVisibility';
import { AutoSaveIndicator, Button, IconButton, InheritToggle } from '../../components/ui';
import { mergeToolsConfig } from './web-search/utils';

const DEFAULT_T3_URL = 'http://127.0.0.1:3773/mcp';
const MIN_TIMEOUT_SECONDS = 60;
const MAX_TIMEOUT_SECONDS = 3600;
type CodingAgentOverrideField = keyof CodingAgentToolOverrides;

const ACTIVE_THREAD_STATUSES = new Set([
  'preparing',
  'starting',
  'running',
  'queued',
  'waiting',
  'needs_approval',
  'needs_input',
  'interrupt_requested',
]);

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
  const pageVisible = usePageVisibility();
  const [threads, setThreads] = useState<CodingAgentThread[]>([]);
  const [threadsLoading, setThreadsLoading] = useState(false);
  const [threadsError, setThreadsError] = useState('');
  const [threadsAttempt, setThreadsAttempt] = useState(0);
  const [threadAction, setThreadAction] = useState('');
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
  const selectionInherited = scope === 'agent'
    && overrides?.project_id === undefined
    && overrides?.provider_instance_id === undefined
    && overrides?.model === undefined;
  const runtimeInherited = scope === 'agent'
    && overrides?.runtime_mode === undefined
    && overrides?.allow_full_access === undefined;
  const timeoutInherited = scope === 'agent' && overrides?.timeout_seconds === undefined;
  const selectedProvider = capabilities?.providers.find(
    (provider) => provider.provider_instance_id === (effective?.provider_instance_id ?? capabilities?.inherited_provider_instance_id),
  );
  const availableModels = selectedProvider?.models ?? [];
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
      setCapabilities(null);
      setCapabilitiesError('');
      setLoadingCapabilities(false);
      return;
    }
    let cancelled = false;
    setLoadingCapabilities(true);
    setCapabilitiesError('');
    readCodingAgentCapabilities(serverId)
      .then((value) => {
        if (!cancelled) setCapabilities(value);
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
  }, [capabilitiesAttempt, serverId, t]);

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

  useEffect(() => {
    if (scope !== 'defaults' || !serverId || activeServer?.status !== 'ready') {
      setThreads([]);
      setThreadsError('');
      setThreadsLoading(false);
      return;
    }
    let cancelled = false;
    setThreadsLoading(true);
    setThreadsError('');
    listCodingAgentThreads(serverId, effective?.project_id ?? null, 20)
      .then((value) => {
        if (!cancelled) setThreads(value);
      })
      .catch((requestError: unknown) => {
        if (!cancelled) {
          setThreads([]);
          setThreadsError(requestError instanceof Error
            ? requestError.message
            : t('tools.codingAgent.threadsFailed'));
        }
      })
      .finally(() => {
        if (!cancelled) setThreadsLoading(false);
      });
    return () => { cancelled = true; };
  }, [activeServer?.status, effective?.project_id, scope, serverId, t, threadsAttempt]);

  useEffect(() => {
    if (!pageVisible || scope !== 'defaults' || threadsLoading || !threads.some((thread) => ACTIVE_THREAD_STATUSES.has(thread.status))) return;
    const timer = window.setTimeout(() => setThreadsAttempt((value) => value + 1), 5000);
    return () => window.clearTimeout(timer);
  }, [pageVisible, scope, threads, threadsLoading]);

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
      else Object.assign(coding, { [field]: effective[field] });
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
      if (selection.path) setProjectWorkspace(selection.path);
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
      )) ?? next.projects[next.projects.length - 1];
      if (created) updateCoding({ project_id: created.id });
      setProjectTitle('');
      setProjectWorkspace('');
      setProjectNotice(t('tools.codingAgent.projectCreated'));
      setThreadsAttempt((value) => value + 1);
    } catch (createError) {
      setProjectNotice(createError instanceof Error
        ? createError.message
        : t('tools.codingAgent.projectCreateFailed'));
    } finally {
      setCreatingProject(false);
    }
  }

  async function handleStopThread(thread: CodingAgentThread) {
    if (!activeServer || threadAction) return;
    if (!window.confirm(t('tools.codingAgent.threadStopConfirm', { title: thread.title }))) return;
    setThreadAction(thread.id);
    setThreadsError('');
    try {
      await interruptCodingAgentThread(activeServer.id, thread.id);
      setProjectNotice(t('tools.codingAgent.threadStopped'));
      setThreadsAttempt((value) => value + 1);
    } catch (stopError) {
      setThreadsError(stopError instanceof Error
        ? stopError.message
        : t('tools.codingAgent.threadsFailed'));
    } finally {
      setThreadAction('');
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

  const fullAccessAvailable = effective.allow_full_access;
  const authNeedsAttention = [
    'auth_pending',
    'browser_opened',
    'waiting_callback',
    'auth_timeout',
    'auth_failed',
  ].includes(authState?.status ?? '');
  return (
    <div className={`terminal-tool-settings-v2 ${scope === 'agent' ? 'is-agent-scope' : 'is-default-scope'}`}>
      {scope === 'agent' ? (
        <div className="tool-config-heading">
          <div className="tool-config-heading__main">
            {onBack ? (
              <IconButton type="button" variant="ghost" className="tool-config-back" disabled={saving} onClick={onBack} label={t('tools.backToList')}>
                <ArrowLeft size={18} />
              </IconButton>
            ) : null}
            <div>
              <h2>{t('tools.codingAgent.agentConfigTitle')}</h2>
              <p>{t('tools.codingAgent.agentConfigDesc')}</p>
            </div>
          </div>
          <AutoSaveIndicator status={saving ? 'saving' : error ? 'error' : timeoutValid ? 'idle' : 'invalid'} t={t} />
        </div>
      ) : null}

      <div className="tool-settings-form terminal-settings-form coding-agent-settings-form">
        {scope === 'defaults' ? (
          <>
            <CodingAgentRuntime
              enabled={effective.enabled}
              activeServer={activeServer}
              capabilities={capabilities}
              authState={authState}
            />

            <details className="settings-card basic-settings-card coding-agent-projects-card coding-agent-collapsible-card">
              <summary className="coding-agent-card-summary">
                <span className="settings-section-title">
                  <strong>{t('tools.codingAgent.projectsTitle')}</strong>
                  <span>{t('tools.codingAgent.projectsSummary', { count: capabilities?.projects.length ?? 0 })}</span>
                </span>
              </summary>
              <div className="card-body">
                <p className="coding-agent-provider-note">{t('tools.codingAgent.projectsDesc')}</p>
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

                <div className="coding-agent-threads-heading">
                  <h4>{t('tools.codingAgent.threadsTitle')}</h4>
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    onClick={() => setThreadsAttempt((value) => value + 1)}
                    disabled={!activeServer || threadsLoading}
                    icon={<RefreshCw size={14} className={threadsLoading ? 'is-spinning' : undefined} />}
                  >
                    {t('tools.codingAgent.threadsRefresh')}
                  </Button>
                </div>
                {threadsLoading ? <p className="muted"><RefreshCw size={14} className="is-spinning" /> {t('tools.codingAgent.threadsLoading')}</p> : null}
                {threadsError ? (
                  <div className="terminal-inline-error" role="alert">
                    <span>{threadsError}</span>
                    <Button type="button" variant="secondary" size="sm" onClick={() => setThreadsAttempt((value) => value + 1)}>{t('common.retry')}</Button>
                  </div>
                ) : null}
                {!threadsLoading && !threadsError && threads.length === 0 ? <p className="muted">{t('tools.codingAgent.threadsEmpty')}</p> : null}
                {threads.length ? (
                  <div className="coding-agent-thread-list">
                    {threads.map((thread) => {
                      const active = ACTIVE_THREAD_STATUSES.has(thread.status);
                      return (
                        <div className="coding-agent-thread-row" key={thread.id}>
                          <div className="coding-agent-thread-main">
                            <strong>{thread.title}</strong>
                            <div className="coding-agent-thread-meta">
                              <span className={`coding-agent-chip${active ? ' is-ok' : ' is-muted'}`}>
                                {t(`tools.codingAgent.threadStatuses.${thread.status}`, undefined, t('common.unknown'))}
                              </span>
                              {thread.provider_instance_id ? <span>{thread.provider_instance_id}</span> : null}
                              {thread.model ? <span>{thread.model}</span> : null}
                              {thread.updated_at ? <span>{formatDateTime(thread.updated_at, locale)}</span> : null}
                            </div>
                          </div>
                          <div className="coding-agent-thread-actions">
                            {thread.link ? <Button type="button" variant="ghost" size="sm" onClick={() => openT3(thread.link ?? '')} icon={<ExternalLink size={14} />}>{t('tools.codingAgent.runtimeOpen')}</Button> : null}
                            {active ? (
                              <Button
                                type="button"
                                variant="danger"
                                size="sm"
                                onClick={() => void handleStopThread(thread)}
                                disabled={threadAction === thread.id}
                                icon={threadAction === thread.id ? <RefreshCw size={14} className="is-spinning" /> : <Square size={13} />}
                              >
                                {threadAction === thread.id ? t('tools.codingAgent.threadStopping') : t('tools.codingAgent.threadStop')}
                              </Button>
                            ) : null}
                          </div>
                        </div>
                      );
                    })}
                  </div>
                ) : null}
              </div>
            </details>
          </>
        ) : null}

        <section className="settings-card basic-settings-card coding-agent-connection-card">
          <div className="card-header">
            <div className="settings-section-title">
              <h3><span className="mcp-auth-heading"><Link2 size={17} />{t('tools.codingAgent.connection')}</span></h3>
              <p>{t('tools.codingAgent.connectionDesc')}</p>
            </div>
            <strong className={`mcp-status mcp-status-${activeServer?.status ?? 'unknown'}`}>
              {activeServer?.status === 'ready' ? <CircleCheck size={15} /> : <CircleOff size={15} />}
              {t(`tools.mcp.statuses.${activeServer?.status ?? 'unknown'}`)}
            </strong>
          </div>
          <div className="card-body">
            {scope === 'agent' ? (
              <div className="setting-row">
                <div className="setting-info">
                  <label>{t('tools.codingAgent.connection')}</label>
                  <p className="setting-desc">{t('tools.codingAgent.connectionInheritedDesc')}</p>
                </div>
                <InheritToggle inherited={connectionInherited} disabled={saving || connecting} onChange={(inherited) => setInherited(['mcp_server_id'], inherited)} label={t('tools.terminal.inheritDefault')} />
              </div>
            ) : null}
            <div className="setting-row coding-agent-connect-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-url">{t('tools.codingAgent.url')}</label>
                <p className="setting-desc">{t('tools.codingAgent.urlDesc')}</p>
              </div>
              <input
                id="coding-agent-url"
                className="coding-agent-url-input"
                value={connectionUrl}
                disabled={connecting || saving || connectionInherited}
                onChange={(event) => setConnectionUrl(event.target.value)}
                placeholder={DEFAULT_T3_URL}
              />
              <Button
                type="button"
                onClick={() => void handleConnect()}
                disabled={connecting || saving || connectionInherited}
                icon={<Bot size={16} />}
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
                  <div className="mcp-summary-item"><span>{t('tools.codingAgent.lastSync')}</span><strong>{activeServer.last_synced_at ? formatDateTime(activeServer.last_synced_at, locale) : t('tools.mcp.never')}</strong></div>
                  <div className="mcp-summary-item"><span>{t('tools.codingAgent.connectionState')}</span><strong>{activeServer.enabled ? t('tools.codingAgent.connectionEnabled') : t('tools.codingAgent.connectionDisabled')}</strong></div>
                  <div className="mcp-summary-item"><span>{t('tools.codingAgent.mcpTools')}</span><strong>{activeServer.tools.length}</strong></div>
                </div>
                {activeServer.tools.length ? (
                  <details className="coding-agent-tool-details">
                    <summary>{t('tools.codingAgent.mcpToolList')}</summary>
                    <div className="coding-agent-tool-list">
                      {activeServer.tools.map((tool) => (
                        <code key={tool.name} className="coding-agent-chip is-muted">{tool.name}</code>
                      ))}
                    </div>
                  </details>
                ) : null}
                <div className="coding-agent-action-row">
                  <Button
                    type="button"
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
                    type="button"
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
              </>
            ) : (
              <p className="muted">{t('tools.codingAgent.notConnected')}</p>
            )}
            {activeServer?.last_error ? <p className="mcp-error-line"><AlertCircle size={15} />{activeServer.last_error}</p> : null}
            {authState?.last_error ? <p className="mcp-error-line"><AlertCircle size={15} />{authState.last_error}</p> : null}
            {error ? <p className="error-text" role="alert">{error}</p> : null}
          </div>
        </section>

        <section className="settings-card basic-settings-card coding-agent-execution-card">
          <div className="card-header">
            <h3>{t('tools.codingAgent.execution')}</h3>
            <AutoSaveIndicator status={saving ? 'saving' : error ? 'error' : timeoutValid ? 'idle' : 'invalid'} t={t} />
          </div>
          <div className="card-body">
            <div className="setting-row">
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
                  disabled={saving || enabledInherited || !effective.mcp_server_id}
                  onChange={(event) => updateCoding({ enabled: event.target.checked })}
                />
                <span className="toggle-slider" />
              </label>
            </div>

            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-project">{t('tools.codingAgent.project')}</label>
                <p className="setting-desc">{t('tools.codingAgent.projectDesc')}</p>
              </div>
              {scope === 'agent' ? <InheritToggle inherited={selectionInherited} disabled={saving} onChange={(inherit) => setInherited(['project_id', 'provider_instance_id', 'model'], inherit)} label={t('tools.terminal.inheritDefault')} /> : null}
              <select
                id="coding-agent-project"
                value={effective.project_id ?? ''}
                disabled={saving || selectionInherited || loadingCapabilities || !effective.mcp_server_id}
                onChange={(event) => updateCoding({ project_id: event.target.value || null })}
              >
                <option value="">{t('tools.codingAgent.autoProject')}</option>
                {effective.project_id && !capabilities?.projects.some((project) => project.id === effective.project_id) ? <option value={effective.project_id}>{effective.project_id}</option> : null}
                {capabilities?.projects.map((project) => <option key={project.id} value={project.id}>{project.title}</option>)}
              </select>
            </div>

            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-provider">{t('tools.codingAgent.provider')}</label>
                <p className="setting-desc">{t('tools.codingAgent.providerDesc')}</p>
              </div>
              <select
                id="coding-agent-provider"
                value={effective.provider_instance_id ?? ''}
                disabled={saving || selectionInherited || loadingCapabilities || !effective.mcp_server_id}
                onChange={(event) => {
                  const providerId = event.target.value || null;
                  const provider = capabilities?.providers.find((item) => item.provider_instance_id === providerId);
                  updateCoding({
                    provider_instance_id: providerId,
                    model: provider?.models[0]?.id ?? null,
                  });
                }}
              >
                <option value="">{t('tools.codingAgent.autoProvider')}</option>
                {effective.provider_instance_id && !capabilities?.providers.some((provider) => provider.provider_instance_id === effective.provider_instance_id) ? <option value={effective.provider_instance_id}>{effective.provider_instance_id}</option> : null}
                {capabilities?.providers.map((provider) => <option key={provider.provider_instance_id} value={provider.provider_instance_id}>{provider.display_name || provider.driver_kind || provider.provider_instance_id}</option>)}
              </select>
            </div>

            <div className="setting-row">
              <div className="setting-info">
                <label htmlFor="coding-agent-model">{t('tools.codingAgent.model')}</label>
                <p className="setting-desc">{t('tools.codingAgent.modelDesc')}</p>
              </div>
              <select
                id="coding-agent-model"
                value={effective.model ?? ''}
                disabled={saving || selectionInherited || loadingCapabilities || !effective.mcp_server_id}
                onChange={(event) => updateCoding({ model: event.target.value || null, ...(event.target.value && !effective.provider_instance_id && selectedProvider ? { provider_instance_id: selectedProvider.provider_instance_id } : {}) })}
              >
                <option value="">{t('tools.codingAgent.autoModel')}</option>
                {effective.model && !availableModels.some((model) => model.id === effective.model) ? <option value={effective.model}>{effective.model}</option> : null}
                {availableModels.map((model) => <option key={model.id} value={model.id}>{model.label || model.id}</option>)}
              </select>
            </div>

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
                  onChange={(event) => updateCoding({
                    allow_full_access: event.target.checked,
                    ...(event.target.checked ? {} : { runtime_mode: 'approval-required' as const }),
                  })}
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
                  aria-invalid={!timeoutValid}
                  onChange={(event) => setTimeoutInput(event.target.value)}
                  onBlur={() => {
                    if (timeoutValid && Number(timeoutInput) !== effective.timeout_seconds) {
                      updateCoding({ timeout_seconds: Number(timeoutInput) });
                    }
                  }}
                />
                <span>{t('tools.codingAgent.seconds')}</span>
                {!timeoutValid ? <span role="alert">{t('ux.codingAgentTimeoutRange')}</span> : null}
              </div>
            </div>
            <details className="coding-agent-function-details">
              <summary>{t('tools.codingAgent.functionDetailsTitle')}</summary>
              <div className="coding-agent-function-list">
                <div className="coding-agent-function-item">
                  <code>t3_code_delegate</code>
                  <p>{t('tools.codingAgent.delegateFunctionDesc')}</p>
                  <div className="coding-agent-function-params">
                    {['task', 'action', 'thread', 'project', 'provider', 'model', 'runtime_mode', 'timeout_seconds'].map((parameter) => (
                      <span key={parameter} className="coding-agent-chip is-muted">{parameter}</span>
                    ))}
                  </div>
                </div>
                <div className="coding-agent-function-item">
                  <code>t3_code_config</code>
                  <p>{t('tools.codingAgent.configFunctionDesc')}</p>
                  <div className="coding-agent-function-params">
                    {['action', 'project', 'provider', 'model', 'runtime_mode', 'timeout_seconds'].map((parameter) => (
                      <span key={parameter} className="coding-agent-chip is-muted">{parameter}</span>
                    ))}
                  </div>
                </div>
              </div>
            </details>
            {error ? <p className="error-text" role="alert">{error}</p> : null}
          </div>
        </section>
      </div>
    </div>
  );
}
