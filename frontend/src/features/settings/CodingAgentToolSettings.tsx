import { useEffect, useRef, useState } from 'react';
import {
  AlertCircle, ArrowLeft, Bot, Check, CircleCheck, CircleOff, Copy, Cpu, Download,
  ExternalLink, FolderOpen, FolderPlus, KeyRound, Link2, ListChecks, LogOut, Package,
  Play, RefreshCw, ShieldCheck, Square, Terminal, Unplug,
} from 'lucide-react';

import type {
  AgentToolsConfig,
  AgentToolsOverrides,
  AgentToolsSettings,
  CodingAgentCapabilities,
  CodingAgentLogTail,
  CodingAgentRuntimeStatus,
  CodingAgentThread,
  CodingAgentToolOverrides,
  CodingAgentVendorStatus,
  McpAuthState,
  McpServer,
} from '../../toolTypes';
import {
  connectCodingAgent,
  createCodingAgentProject,
  getMcpAuthState,
  installCodingAgentProvider,
  installCodingAgentRuntime,
  interruptCodingAgentThread,
  listCodingAgentThreads,
  loginCodingAgentProvider,
  logoutCodingAgentProvider,
  pickDirectory,
  readAgentToolsConfig,
  readCodingAgentCapabilities,
  readCodingAgentConnection,
  readCodingAgentLogs,
  readCodingAgentRuntime,
  readToolDefaults,
  reauthorizeMcpServer,
  refreshCodingAgentRuntime,
  refreshMcpServer,
  startCodingAgentRuntime,
  stopCodingAgentRuntime,
  updateAgentToolsConfig,
  updateCodingAgentRuntime,
  updateMcpServerEnabled,
  updateToolDefaults,
} from '../../api';
import { useI18n } from '../../i18n';
import { formatDateTime } from '../../utils/format';
import { useClipboard } from '../../hooks/useClipboard';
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
  const pairingTokenClipboard = useClipboard();
  const pairingUrlClipboard = useClipboard();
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
  const [runtime, setRuntime] = useState<CodingAgentRuntimeStatus | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(true);
  const [runtimeAction, setRuntimeAction] = useState('');
  const [runtimeError, setRuntimeError] = useState('');
  const [runtimeLogs, setRuntimeLogs] = useState<CodingAgentLogTail | null>(null);
  const [logsVisible, setLogsVisible] = useState(false);
  const [providerAction, setProviderAction] = useState('');
  const [showAllProviders, setShowAllProviders] = useState(false);
  const [connectionAction, setConnectionAction] = useState('');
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
  const visibleProviders = runtime?.providers.filter((provider) => (
    showAllProviders || provider.installed || provider.login_state === 'signed_in'
  )) ?? [];
  const hiddenProviderCount = (runtime?.providers.length ?? 0) - visibleProviders.length;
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
    let cancelled = false;
    setRuntimeLoading(true);
    readCodingAgentRuntime()
      .then((value) => {
        if (!cancelled) {
          setRuntime(value);
          setRuntimeError('');
        }
      })
      .catch((requestError: unknown) => {
        if (!cancelled) {
          setRuntimeError(requestError instanceof Error
            ? requestError.message
            : t('tools.codingAgent.runtimeLoadFailed'));
        }
      })
      .finally(() => {
        if (!cancelled) setRuntimeLoading(false);
      });
    return () => { cancelled = true; };
  }, [loadAttempt, t]);

  const runtimeBusy = runtimeAction !== '' || runtime?.operation?.in_progress === true;
  useEffect(() => {
    if (!runtimeBusy) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      readCodingAgentRuntime()
        .then((value) => {
          if (!cancelled) setRuntime(value);
        })
        .catch(() => { /* keep the last known status while the operation runs */ });
    }, 2500);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [runtimeBusy]);

  useEffect(() => {
    if (runtimeBusy) return;
    let cancelled = false;
    const timer = window.setInterval(() => {
      readCodingAgentRuntime()
        .then((value) => {
          if (!cancelled) setRuntime(value);
        })
        .catch(() => { /* keep the last known status while T3 starts */ });
    }, 5000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [runtimeBusy]);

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
    if (scope !== 'defaults' || threadsLoading || !threads.some((thread) => ACTIVE_THREAD_STATUSES.has(thread.status))) return;
    const timer = window.setTimeout(() => setThreadsAttempt((value) => value + 1), 5000);
    return () => window.clearTimeout(timer);
  }, [scope, threads, threadsLoading]);

  useEffect(() => {
    if (!logsVisible) return;
    let cancelled = false;
    const load = () => {
      readCodingAgentLogs(200)
        .then((value) => {
          if (!cancelled) setRuntimeLogs(value);
        })
        .catch((requestError: unknown) => {
          if (!cancelled) {
            setRuntimeLogs({
              path: runtime?.t3_code.log_path ?? '',
              lines: [requestError instanceof Error ? requestError.message : t('tools.codingAgent.runtimeActionFailed')],
            });
          }
        });
    };
    load();
    const timer = window.setInterval(load, runtime?.operation?.in_progress ? 2500 : 10000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [logsVisible, runtime?.operation?.in_progress, runtime?.t3_code.log_path, t]);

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

  function setFieldInherited(field: CodingAgentOverrideField, inherited: boolean) {
    if (!settings || !effective || scope !== 'agent' || savingRef.current) return;
    const nextCoding = { ...settings.overrides.coding_agent };
    if (inherited) {
      delete nextCoding[field];
    } else {
      nextCoding[field] = effective[field] as never;
    }
    const nextOverrides = { ...settings.overrides, coding_agent: nextCoding };
    const nextSettings = {
      ...settings,
      overrides: nextOverrides,
      effective: mergeToolsConfig(settings.defaults, nextOverrides),
    };
    setSettings(nextSettings);
    void persist(null, nextSettings);
  }

  function setSelectionInherited(inherited: boolean) {
    if (!settings || !effective || scope !== 'agent' || savingRef.current) return;
    const nextCoding = { ...settings.overrides.coding_agent };
    if (inherited) {
      delete nextCoding.project_id;
      delete nextCoding.provider_instance_id;
      delete nextCoding.model;
    } else {
      nextCoding.project_id = effective.project_id;
      nextCoding.provider_instance_id = effective.provider_instance_id;
      nextCoding.model = effective.model;
    }
    const nextOverrides = { ...settings.overrides, coding_agent: nextCoding };
    const nextSettings = {
      ...settings,
      overrides: nextOverrides,
      effective: mergeToolsConfig(settings.defaults, nextOverrides),
    };
    setSettings(nextSettings);
    void persist(null, nextSettings);
  }

  function setRuntimeInherited(inherited: boolean) {
    if (!settings || !effective || scope !== 'agent' || savingRef.current) return;
    const nextCoding = { ...settings.overrides.coding_agent };
    if (inherited) {
      delete nextCoding.runtime_mode;
      delete nextCoding.allow_full_access;
    } else {
      nextCoding.runtime_mode = effective.runtime_mode;
      nextCoding.allow_full_access = effective.allow_full_access;
    }
    const nextOverrides = { ...settings.overrides, coding_agent: nextCoding };
    const nextSettings = {
      ...settings,
      overrides: nextOverrides,
      effective: mergeToolsConfig(settings.defaults, nextOverrides),
    };
    setSettings(nextSettings);
    void persist(null, nextSettings);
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

  async function handleProviderLogin(provider: CodingAgentVendorStatus) {
    if (providerAction) return;
    if (!provider.installed) return;
    if (!provider.login_supported) {
      openT3(t3?.providers_url ?? '');
      return;
    }
    if (!window.confirm(t('tools.codingAgent.providerLoginConfirm', { name: provider.display_name }))) {
      return;
    }
    setProviderAction(`login:${provider.driver_kind}`);
    setRuntimeError('');
    try {
      setRuntime(await loginCodingAgentProvider(provider.driver_kind));
    } catch (actionError) {
      setRuntimeError(actionError instanceof Error
        ? actionError.message
        : t('tools.codingAgent.runtimeActionFailed'));
    } finally {
      setProviderAction('');
    }
  }

  async function handleProviderLogout(provider: CodingAgentVendorStatus) {
    if (providerAction) return;
    if (!window.confirm(t('tools.codingAgent.providerLogoutConfirm', { name: provider.display_name }))) {
      return;
    }
    setProviderAction(`logout:${provider.driver_kind}`);
    setRuntimeError('');
    try {
      setRuntime(await logoutCodingAgentProvider(provider.driver_kind));
    } catch (actionError) {
      setRuntimeError(actionError instanceof Error
        ? actionError.message
        : t('tools.codingAgent.runtimeActionFailed'));
    } finally {
      setProviderAction('');
    }
  }

  async function handleRuntimeAction(action: 'refresh' | 'install' | 'update' | 'start' | 'stop') {
    if (runtimeAction) return;
    if (action === 'install' && !window.confirm(t('tools.codingAgent.runtimeInstallConfirm'))) return;
    if (action === 'update' && !window.confirm(t('tools.codingAgent.runtimeUpdateConfirm'))) return;
    if (action === 'stop' && !window.confirm(t('tools.codingAgent.runtimeStopConfirm'))) return;
    setRuntimeAction(action);
    setRuntimeError('');
    try {
      const next = action === 'install'
        ? await installCodingAgentRuntime()
        : action === 'update'
          ? await updateCodingAgentRuntime()
          : action === 'start'
            ? await startCodingAgentRuntime()
            : action === 'stop'
              ? await stopCodingAgentRuntime()
              : await refreshCodingAgentRuntime();
      setRuntime(next);
    } catch (actionError) {
      setRuntimeError(actionError instanceof Error
        ? actionError.message
        : t('tools.codingAgent.runtimeActionFailed'));
    } finally {
      setRuntimeAction('');
      setLoadAttempt((value) => value + 1);
    }
  }

  async function handleProviderInstall(provider: CodingAgentVendorStatus) {
    if (providerAction) return;
    if (!window.confirm(t('tools.codingAgent.runtimeProviderInstallConfirm', { name: provider.display_name }))) {
      return;
    }
    setProviderAction(`install:${provider.driver_kind}`);
    setRuntimeError('');
    try {
      setRuntime(await installCodingAgentProvider(provider.driver_kind));
    } catch (actionError) {
      setRuntimeError(actionError instanceof Error
        ? actionError.message
        : t('tools.codingAgent.runtimeActionFailed'));
    } finally {
      setProviderAction('');
    }
  }

  function openT3(url: string) {
    if (!url) return;
    window.open(url, '_blank', 'noopener,noreferrer');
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

  async function toggleRuntimeLogs() {
    if (logsVisible) {
      setLogsVisible(false);
      return;
    }
    setLogsVisible(true);
    try {
      setRuntimeLogs(await readCodingAgentLogs(200));
    } catch (logError) {
      setRuntimeLogs({
        path: runtime?.t3_code.log_path ?? '',
        lines: [logError instanceof Error ? logError.message : t('tools.codingAgent.runtimeActionFailed')],
      });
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
  const t3 = runtime?.t3_code;
  const operation = runtime?.operation ?? null;
  const operationBusy = runtimeAction !== '' || operation?.in_progress === true;
  const t3UpdateAvailable = t3
    ? t3.update_available === true || !t3.latest_version
    : false;
  const operationProvider = operation?.provider
    ? runtime?.providers.find((provider) => provider.driver_kind === operation.provider || provider.display_name === operation.provider)
    : undefined;
  const operationText = runtimeAction === 'install'
    ? t('tools.codingAgent.runtimeInstalling')
    : runtimeAction === 'update'
      ? t('tools.codingAgent.runtimeUpdating')
      : runtimeAction === 'start'
        ? t('tools.codingAgent.runtimeStarting')
        : runtimeAction === 'stop'
          ? t('tools.codingAgent.runtimeStopping')
          : runtimeAction === 'refresh'
            ? t('tools.codingAgent.runtimeRefreshing')
            : operation && (operation.in_progress || operation.error)
              ? operation.kind === 'install_provider'
                ? t('tools.codingAgent.runtimeProviderInstalling', {
                  name: operationProvider?.display_name ?? operation.provider ?? '',
                })
                : operation.kind === 'login_provider'
                  ? t('tools.codingAgent.runtimeProviderSigningIn', {
                    name: operationProvider?.display_name ?? operation.provider ?? '',
                  })
                  : operation.kind === 'logout_provider'
                    ? t('tools.codingAgent.runtimeProviderSigningOut', {
                      name: operationProvider?.display_name ?? operation.provider ?? '',
                    })
                    : operation.kind === 'update_t3'
                      ? t('tools.codingAgent.runtimeUpdating')
                      : t('tools.codingAgent.runtimeInstalling')
              : '';
  const runtimeState = runtimeLoading && !runtime
    ? t('tools.codingAgent.runtimeRefreshing')
    : !t3?.installed
      ? t('tools.codingAgent.runtimeNotInstalled')
      : t3.running
        ? t('tools.codingAgent.runtimeRunning')
        : t('tools.codingAgent.runtimeStopped');
  const onboardingSteps = [
    { label: t('tools.codingAgent.runtimeStepInstalled'), done: t3?.installed === true },
    { label: t('tools.codingAgent.runtimeStepRunning'), done: t3?.running === true },
    { label: t('tools.codingAgent.runtimeStepConnected'), done: activeServer?.status === 'ready' },
    {
      label: t('tools.codingAgent.runtimeStepAuthorized'),
      done: authState?.status === 'connected'
        || (activeServer?.status === 'ready' && ['idle', 'unsupported'].includes(authState?.status ?? '')),
    },
    {
      label: t('tools.codingAgent.runtimeStepProvider'),
      done: (capabilities?.providers.length ?? 0) > 0
        || (runtime?.providers ?? []).some((provider) => provider.login_state === 'signed_in'),
    },
    { label: t('tools.codingAgent.runtimeStepProject'), done: (capabilities?.projects.length ?? 0) > 0 },
    { label: t('tools.codingAgent.runtimeStepEnabled'), done: effective.enabled },
  ];
  const completedStepCount = onboardingSteps.filter((step) => step.done).length;

  return (
    <div className={`terminal-tool-settings-v2 ${scope === 'agent' ? 'is-agent-scope' : 'is-default-scope'}`}>
      {scope === 'agent' ? (
        <div className="tool-config-heading">
          <div className="tool-config-heading__main">
            {onBack ? (
              <IconButton type="button" variant="ghost" className="tool-config-back" onClick={onBack} label={t('tools.backToList')}>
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
            <section className="settings-card basic-settings-card coding-agent-runtime-card">
              <div className="card-header">
                <div className="settings-section-title">
                  <h3><span className="mcp-auth-heading"><Cpu size={17} />{t('tools.codingAgent.runtimeTitle')}</span></h3>
                  <p>{t('tools.codingAgent.runtimeDesc')}</p>
                </div>
                <strong className={`mcp-status mcp-status-${t3?.running ? 'ready' : t3?.installed ? 'offline' : 'unknown'}`}>
                  {t3?.running ? <CircleCheck size={15} /> : <CircleOff size={15} />}
                  {runtimeState}
                </strong>
              </div>
              <div className="card-body">
                {runtimeLoading && !runtime ? (
                  <p className="muted"><RefreshCw size={14} className="is-spinning" /> {t('tools.codingAgent.runtimeRefreshing')}</p>
                ) : null}
                {runtime && !runtime.supported ? <p className="mcp-error-line"><AlertCircle size={15} />{t('tools.codingAgent.runtimeUnsupported')}</p> : null}
                {t3 ? (
                  <>
                  <div className="mcp-summary-grid coding-agent-runtime-summary">
                    <div className="mcp-summary-item">
                      <span>{t('tools.codingAgent.runtimeStatus')}</span>
                      <strong>
                        {runtimeState}
                        {t3.running ? ` · ${t3.managed ? t('tools.codingAgent.runtimeManaged') : t('tools.codingAgent.runtimeExternal')}` : ''}
                      </strong>
                    </div>
                    <div className="mcp-summary-item"><span>{t('tools.codingAgent.runtimeVersion')}</span><strong>{t3.version || '—'}</strong></div>
                    <div className="mcp-summary-item"><span>{t('tools.codingAgent.runtimeAvailableVersion')}</span><strong>{t3.latest_version || '—'}</strong></div>
                  </div>
                  <details className="coding-agent-technical-details">
                    <summary>{t('tools.codingAgent.runtimeTechnicalDetails')}</summary>
                    <div className="coding-agent-technical-grid">
                      <div className="mcp-summary-item coding-agent-runtime-summary__path">
                        <span>{t('tools.codingAgent.runtimePath')}</span>
                        <strong className="coding-agent-path" title={t3.executable || undefined}>{t3.executable || '—'}</strong>
                      </div>
                      <div className="mcp-summary-item"><span>{t('tools.codingAgent.runtimePid')}</span><strong>{t3.pid ?? '—'}</strong></div>
                      <div className="mcp-summary-item"><span>{t('tools.codingAgent.mcpUrl')}</span><strong className="coding-agent-path">{t3.mcp_url}</strong></div>
                    </div>
                  </details>
                  </>
                ) : null}
                {t3?.pairing_token || t3?.pairing_url ? (
                  <details className="coding-agent-pairing" open>
                    <summary className="coding-agent-pairing__summary">
                      <KeyRound size={15} />
                      <strong>{t('tools.codingAgent.pairingTitle')}</strong>
                      <span>{t('tools.codingAgent.pairingDesc')}</span>
                    </summary>
                    <div className="coding-agent-pairing__body">
                      <code className="coding-agent-pairing__token" title={t3.pairing_token ?? undefined}>
                        {t3.pairing_token || '—'}
                      </code>
                      <div className="coding-agent-pairing__actions">
                        <Button
                          type="button"
                          size="sm"
                          variant="secondary"
                          disabled={!t3.pairing_token}
                          onClick={() => void pairingTokenClipboard.copy(t3.pairing_token ?? '')}
                          icon={pairingTokenClipboard.copied ? <Check size={14} /> : <Copy size={14} />}
                        >
                          {pairingTokenClipboard.copied
                            ? t('tools.codingAgent.pairingCopied')
                            : t('tools.codingAgent.pairingCopyToken')}
                        </Button>
                        {t3.pairing_url ? (
                          <Button
                            type="button"
                            size="sm"
                            onClick={() => openT3(t3.pairing_url ?? '')}
                            icon={<ExternalLink size={14} />}
                          >
                            {t('tools.codingAgent.pairingOpen')}
                          </Button>
                        ) : null}
                        {t3.pairing_url ? (
                          <IconButton
                            type="button"
                            variant="ghost"
                            size="sm"
                            onClick={() => void pairingUrlClipboard.copy(t3.pairing_url ?? '')}
                            label={pairingUrlClipboard.copied
                              ? t('tools.codingAgent.pairingCopied')
                              : t('tools.codingAgent.pairingCopyUrl')}
                          >
                            {pairingUrlClipboard.copied ? <Check size={15} /> : <Copy size={15} />}
                          </IconButton>
                        ) : null}
                      </div>
                    </div>
                    <p className="coding-agent-pairing__note">{t('tools.codingAgent.pairingNote')}</p>
                  </details>
                ) : null}
                <div className="coding-agent-action-row coding-agent-runtime-actions">
                  <div className="coding-agent-action-group">
                    {!t3?.installed ? (
                      <>
                        <Button
                          type="button"
                          onClick={() => void handleRuntimeAction('install')}
                          disabled={operationBusy || !runtime?.supported || runtime?.t3_code.install_supported === false}
                          icon={operationBusy ? <RefreshCw size={15} className="is-spinning" /> : <Download size={15} />}
                        >
                          {runtimeAction === 'install' ? t('tools.codingAgent.runtimeInstalling') : t('tools.codingAgent.runtimeInstall')}
                        </Button>
                        <Button
                          type="button"
                          variant="secondary"
                          onClick={() => openT3('https://t3.codes/download')}
                          icon={<ExternalLink size={15} />}
                        >
                          {t('tools.codingAgent.runtimeDownloadApp')}
                        </Button>
                      </>
                    ) : (
                      <>
                        {t3.running && t3.managed ? (
                          <Button
                            type="button"
                            variant="danger"
                            onClick={() => void handleRuntimeAction('stop')}
                            disabled={operationBusy || !t3.managed}
                            title={!t3.managed ? t('tools.codingAgent.runtimeExternal') : undefined}
                            icon={runtimeAction === 'stop' ? <RefreshCw size={15} className="is-spinning" /> : <Square size={14} />}
                          >
                            {runtimeAction === 'stop' ? t('tools.codingAgent.runtimeStopping') : t('tools.codingAgent.runtimeStop')}
                          </Button>
                        ) : !t3.running ? (
                          <Button
                            type="button"
                            onClick={() => void handleRuntimeAction('start')}
                            disabled={operationBusy}
                            icon={runtimeAction === 'start' ? <RefreshCw size={15} className="is-spinning" /> : <Play size={15} />}
                          >
                            {runtimeAction === 'start' ? t('tools.codingAgent.runtimeStarting') : t('tools.codingAgent.runtimeStart')}
                          </Button>
                        ) : null}
                        <Button
                          type="button"
                          variant="secondary"
                          onClick={() => void handleRuntimeAction('update')}
                          disabled={operationBusy || !t3UpdateAvailable}
                          title={!t3UpdateAvailable && t3.latest_version
                            ? t('tools.codingAgent.runtimeLatestVersion', { version: t3.latest_version })
                            : undefined}
                          icon={runtimeAction === 'update'
                            ? <RefreshCw size={15} className="is-spinning" />
                            : t3UpdateAvailable
                              ? <Download size={15} />
                              : <CircleCheck size={15} />}
                        >
                          {runtimeAction === 'update'
                            ? t('tools.codingAgent.runtimeUpdating')
                            : t3UpdateAvailable
                              ? t('tools.codingAgent.runtimeUpdate')
                              : t('tools.codingAgent.runtimeUpToDate')}
                        </Button>
                        <Button
                          type="button"
                          variant={t3.running ? 'primary' : 'secondary'}
                          onClick={() => openT3(t3.web_url)}
                          disabled={!t3.running}
                          title={t('tools.codingAgent.runtimeOpenHint')}
                          icon={<ExternalLink size={15} />}
                        >
                          {t('tools.codingAgent.runtimeOpen')}
                        </Button>
                      </>
                    )}
                  </div>
                </div>
                <details className="coding-agent-runtime-secondary">
                  <summary>{t('tools.codingAgent.runtimeMoreActions')}</summary>
                  <div className="coding-agent-action-group">
                    <Button
                      type="button"
                      variant="ghost"
                      onClick={() => void handleRuntimeAction('refresh')}
                      disabled={operationBusy}
                      icon={<RefreshCw size={15} className={runtimeAction === 'refresh' ? 'is-spinning' : undefined} />}
                    >
                      {t('tools.codingAgent.runtimeRefresh')}
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      onClick={() => openT3(t3?.access_url ?? '')}
                      disabled={!t3?.running}
                      title={t('tools.codingAgent.runtimeAccessHint')}
                      icon={<ShieldCheck size={15} />}
                    >
                      {t('tools.codingAgent.runtimeAccess')}
                    </Button>
                    <Button
                      type="button"
                      variant="ghost"
                      onClick={() => void toggleRuntimeLogs()}
                      icon={<Terminal size={15} />}
                    >
                      {logsVisible ? t('tools.codingAgent.runtimeHideLogs') : t('tools.codingAgent.runtimeShowLogs')}
                    </Button>
                  </div>
                </details>
                {!t3?.installed ? (
                  <p className="coding-agent-install-hint">
                    {t('tools.codingAgent.runtimeInstallHint', { command: runtime?.t3_code.install_hint || 'curl -fsSL https://t3.codes/install.sh | sh' })}
                  </p>
                ) : null}
                {operationText ? (
                  <p className={`coding-agent-operation${operation?.error ? ' is-error' : ''}`} role="status">
                    {operation?.error
                      ? t('tools.codingAgent.runtimeOperationFailed', { error: operation.error })
                      : <><RefreshCw size={14} className="is-spinning" /> {operationText}</>}
                  </p>
                ) : null}
                {runtimeError ? <p className="mcp-error-line" role="alert"><AlertCircle size={15} />{runtimeError}</p> : null}
                {t3?.last_error && !runtimeError ? <p className="mcp-error-line"><AlertCircle size={15} />{t3.last_error}</p> : null}
                {logsVisible ? (
                  <div className="coding-agent-log-panel">
                    <div className="coding-agent-log-header">
                      <span>{t('tools.codingAgent.runtimeLogs')}</span>
                      <code>{runtimeLogs?.path || t3?.log_path || ''}</code>
                      <Button type="button" variant="ghost" size="sm" onClick={() => setLogsVisible(false)}>{t('tools.codingAgent.runtimeHideLogs')}</Button>
                    </div>
                    <pre>{runtimeLogs?.lines.length ? runtimeLogs.lines.join('\n') : t('tools.codingAgent.runtimeNoLogs')}</pre>
                  </div>
                ) : null}
                <details className="coding-agent-checklist">
                  <summary className="coding-agent-checklist-title">
                    <ListChecks size={15} />
                    <span>{t('tools.codingAgent.runtimeFirstRun')}</span>
                    <span className="coding-agent-checklist-progress">{completedStepCount}/{onboardingSteps.length}</span>
                  </summary>
                  <div className="coding-agent-checklist-grid">
                    {onboardingSteps.map((step) => (
                      <div key={step.label} className={`coding-agent-checklist-item${step.done ? ' is-done' : ''}`}>
                        {step.done ? <CircleCheck size={15} /> : <CircleOff size={15} />}
                        <span>{step.label}</span>
                        <small>{step.done ? t('tools.codingAgent.runtimeStepDone') : t('tools.codingAgent.runtimeStepTodo')}</small>
                      </div>
                    ))}
                  </div>
                </details>
              </div>
            </section>

            <section className="settings-card basic-settings-card coding-agent-providers-card">
              <div className="card-header">
                <div className="settings-section-title">
                  <h3><span className="mcp-auth-heading"><Package size={17} />{t('tools.codingAgent.providersTitle')}</span></h3>
                  <p>{t('tools.codingAgent.providersDesc')}</p>
                </div>
              </div>
              <div className="card-body">
                {runtimeLoading && !runtime ? (
                  <p className="muted"><RefreshCw size={14} className="is-spinning" /> {t('tools.codingAgent.runtimeRefreshing')}</p>
                ) : null}
                {runtime?.providers.length ? visibleProviders.map((provider) => {
                  const installingProvider = providerAction === `install:${provider.driver_kind}`
                    || (operation?.in_progress === true
                      && operation.kind === 'install_provider'
                      && operation.provider === provider.driver_kind);
                  const signingInProvider = providerAction === `login:${provider.driver_kind}`
                    || (operation?.in_progress === true
                      && operation.kind === 'login_provider'
                      && operation.provider === provider.driver_kind);
                  const signingOutProvider = providerAction === `logout:${provider.driver_kind}`
                    || (operation?.in_progress === true
                      && operation.kind === 'logout_provider'
                      && operation.provider === provider.driver_kind);
                  const providerBusy = installingProvider || signingInProvider || signingOutProvider;
                  const loginLabel = provider.login_state === 'signed_in'
                    ? t('tools.codingAgent.providerSignedIn')
                    : provider.login_state === 'signed_out'
                      ? t('tools.codingAgent.providerSignedOut')
                      : provider.login_state === 'not_installed'
                        ? t('tools.codingAgent.providerNotInstalled')
                        : t('tools.codingAgent.providerLoginUnknown');
                  const sourceLabel = provider.source === 't3_managed'
                    ? t('tools.codingAgent.providerSourceT3')
                    : provider.source === 'vscode'
                      ? t('tools.codingAgent.providerSourceVscode')
                      : t('tools.codingAgent.providerSourcePath');
                  return (
                    <div className="coding-agent-provider-row" key={provider.driver_kind}>
                      <div className="coding-agent-provider-main">
                        <div className="coding-agent-provider-title">
                          <strong>{provider.display_name}</strong>
                          <span className={`coding-agent-chip${provider.installed ? ' is-ok' : ' is-muted'}`}>
                            {provider.installed ? t('tools.codingAgent.providerInstalled') : t('tools.codingAgent.providerNotInstalled')}
                          </span>
                          <span className={`coding-agent-chip${provider.login_state === 'signed_in' ? ' is-ok' : provider.login_state === 'signed_out' ? ' is-warn' : ' is-muted'}`}>
                            {loginLabel}
                          </span>
                        </div>
                        <div className="coding-agent-provider-meta">
                          {provider.version ? (
                            <span className="coding-agent-provider-fact">
                              <span className="coding-agent-provider-fact-label">{t('tools.codingAgent.providerVersion')}</span>
                              {provider.version}
                            </span>
                          ) : null}
                          {provider.source ? (
                            <span className="coding-agent-provider-fact">
                              <span className="coding-agent-provider-fact-label">{t('tools.codingAgent.providerSource')}</span>
                              {sourceLabel}
                            </span>
                          ) : null}
                        </div>
                        {provider.executable ? (
                          <div className="coding-agent-provider-path-row" title={provider.executable}>
                            <FolderOpen size={13} />
                            <code className="coding-agent-path">{provider.executable}</code>
                          </div>
                        ) : null}
                        {provider.login_detail ? <p className="coding-agent-provider-note">{provider.login_detail}</p> : null}
                        {!provider.install_supported ? (
                          <p className="coding-agent-provider-note">
                            {t('tools.codingAgent.providerInstallUnsupported')}
                            {provider.install_hint ? <> <code className="coding-agent-path">{provider.install_hint}</code></> : null}
                          </p>
                        ) : null}
                        {provider.installed && !provider.login_supported && provider.login_command ? (
                          <p className="coding-agent-provider-note">
                            {t('tools.codingAgent.providerLoginHint', { command: provider.login_command })}
                          </p>
                        ) : null}
                      </div>
                      <div className="coding-agent-provider-actions">
                        <div className="coding-agent-provider-actions-main">
                          <Button
                            type="button"
                            variant={provider.installed ? 'secondary' : 'primary'}
                            size="sm"
                            onClick={() => void handleProviderInstall(provider)}
                            disabled={providerBusy || operationBusy || !provider.install_supported}
                            icon={installingProvider ? <RefreshCw size={14} className="is-spinning" /> : <Download size={14} />}
                          >
                            {installingProvider
                              ? t('tools.codingAgent.providerInstallRunning')
                              : provider.installed
                                ? t('tools.codingAgent.providerUpdate')
                                : t('tools.codingAgent.providerInstall')}
                          </Button>
                          {provider.installed && provider.login_supported ? (
                            <Button
                              type="button"
                              variant="secondary"
                              size="sm"
                              onClick={() => void handleProviderLogin(provider)}
                              disabled={providerBusy || operationBusy}
                              icon={signingInProvider ? <RefreshCw size={14} className="is-spinning" /> : <KeyRound size={14} />}
                            >
                              {signingInProvider
                                ? t('tools.codingAgent.providerSigningIn')
                                : t('tools.codingAgent.providerLogin')}
                            </Button>
                          ) : null}
                          {provider.installed && provider.logout_supported && provider.login_state === 'signed_in' ? (
                            <Button
                              type="button"
                              variant="ghost"
                              size="sm"
                              onClick={() => void handleProviderLogout(provider)}
                              disabled={providerBusy || operationBusy}
                              icon={signingOutProvider ? <RefreshCw size={14} className="is-spinning" /> : <LogOut size={14} />}
                            >
                              {signingOutProvider
                                ? t('tools.codingAgent.providerSigningOut')
                                : t('tools.codingAgent.providerLogout')}
                            </Button>
                          ) : null}
                        </div>
                        <div className="coding-agent-provider-actions-links">
                          <IconButton
                            type="button"
                            variant="ghost"
                            size="sm"
                            onClick={() => openT3(t3?.providers_url ?? '')}
                            disabled={!t3?.running}
                            label={t('tools.codingAgent.providerOpenLogin')}
                          >
                            <Link2 size={15} />
                          </IconButton>
                          <IconButton
                            type="button"
                            variant="ghost"
                            size="sm"
                            onClick={() => openT3(provider.docs_url)}
                            label={t('tools.codingAgent.providerOpenDocs')}
                          >
                            <ExternalLink size={15} />
                          </IconButton>
                        </div>
                      </div>
                    </div>
                  );
                }) : (
                  <p className="muted">{t('tools.codingAgent.providersEmpty')}</p>
                )}
                {runtime?.providers.length && (hiddenProviderCount > 0 || showAllProviders) ? (
                  <div className="coding-agent-provider-filter">
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => setShowAllProviders((value) => !value)}
                    >
                      {showAllProviders
                        ? t('tools.codingAgent.providersShowConfigured')
                        : t('tools.codingAgent.providersShowAll', { count: hiddenProviderCount })}
                    </Button>
                  </div>
                ) : null}
              </div>
            </section>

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
                <InheritToggle inherited={connectionInherited} disabled={saving || connecting} onChange={(inherited) => setFieldInherited('mcp_server_id', inherited)} label={t('tools.terminal.inheritDefault')} />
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
              {scope === 'agent' ? <InheritToggle inherited={enabledInherited} disabled={saving} onChange={(inherited) => setFieldInherited('enabled', inherited)} label={t('tools.terminal.inheritDefault')} /> : null}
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
              {scope === 'agent' ? <InheritToggle inherited={selectionInherited} disabled={saving} onChange={setSelectionInherited} label={t('tools.terminal.inheritDefault')} /> : null}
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
              {scope === 'agent' ? <InheritToggle inherited={runtimeInherited} disabled={saving} onChange={setRuntimeInherited} label={t('tools.terminal.inheritDefault')} /> : null}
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
              {scope === 'agent' ? <InheritToggle inherited={timeoutInherited} disabled={saving} onChange={(inherited) => setFieldInherited('timeout_seconds', inherited)} label={t('tools.terminal.inheritDefault')} /> : null}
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
