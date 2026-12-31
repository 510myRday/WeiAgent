import { useCallback, useEffect, useImperativeHandle, useRef, useState, type Ref } from 'react';
import { AlertCircle, Check, ChevronDown, ChevronUp, CircleCheck, CircleOff, Copy, Cpu, Download, ExternalLink, FolderOpen, KeyRound, ListChecks, LogOut, Package, Play, RefreshCw, ShieldCheck, Square, Terminal } from 'lucide-react';
import { Button, IconButton } from '../../components/ui';
import { useClipboard } from '../../hooks/useClipboard';
import { pollWhileVisible } from '../../hooks/usePolling';
import { useI18n } from '../../i18n';
import type {
  CodingAgentCapabilities,
  CodingAgentLogTail,
  CodingAgentRuntimeStatus,
  CodingAgentVendorStatus,
  McpAuthState,
  McpServer,
} from '../../toolTypes';
import {
  installCodingAgentProvider,
  installCodingAgentRuntime,
  loginCodingAgentProvider,
  logoutCodingAgentProvider,
  readCodingAgentLogs,
  readCodingAgentRuntime,
  refreshCodingAgentRuntime,
  startCodingAgentRuntime,
  stopCodingAgentRuntime,
  updateCodingAgentRuntime,
} from '../../api';

export function openT3(url: string) {
  if (url) window.open(url, '_blank', 'noopener,noreferrer');
}

const runtimeActions = {
  refresh: refreshCodingAgentRuntime,
  install: installCodingAgentRuntime,
  update: updateCodingAgentRuntime,
  start: startCodingAgentRuntime,
  stop: stopCodingAgentRuntime,
};

const providerActions = {
  install: installCodingAgentProvider,
  login: loginCodingAgentProvider,
  logout: logoutCodingAgentProvider,
};

type Props = {
  enabled: boolean;
  onStatus: (value: CodingAgentRuntimeStatus) => void;
  onRefresh: () => void;
  setupRef: Ref<() => void>;
  onStarted: () => void;
  activeServer?: McpServer;
  capabilities: CodingAgentCapabilities | null;
  authState: McpAuthState | null;
};

export function CodingAgentRuntime({ setupRef, onStarted, onStatus, onRefresh, enabled, activeServer, capabilities, authState }: Props) {
  const { t } = useI18n();
  const pairingTokenClipboard = useClipboard();
  const pairingUrlClipboard = useClipboard();
  const [runtime, setRuntime] = useState<CodingAgentRuntimeStatus | null>(null);
  const [pairing, setPairing] = useState<CodingAgentRuntimeStatus['t3_code']>();
  const revealId = useRef(0);
  function hidePairing() {
    ++revealId.current;
    setPairing(undefined);
  }
  async function revealPairing() {
    const id = ++revealId.current;
    try {
      const response = await readCodingAgentRuntime(true);
      if (id === revealId.current) setPairing(response.t3_code);
    } catch (cause) {
      setRuntimeError(String(cause));
    }
  }
  useEffect(() => hidePairing(), [runtime?.t3_code.pid, runtime?.t3_code.running]);
  const prev = useRef<CodingAgentRuntimeStatus | null>(null);
  const onRefreshRef = useRef(onRefresh);
  onRefreshRef.current = onRefresh;
  useEffect(() => {
    if (!runtime) return;
    onStatus(runtime);
    const last = prev.current;
    prev.current = runtime;
    if (last && (last.t3_code.running !== runtime.t3_code.running
      || (last.operation?.in_progress && !runtime.operation?.in_progress)
      || last.providers.map(p => p.login_state).join() !== runtime.providers.map(p => p.login_state).join())) {
      onRefreshRef.current();
    }
  }, [runtime, onStatus]);
  const [runtimeLoading, setRuntimeLoading] = useState(true);
  const [runtimeAction, setRuntimeAction] = useState('');
  const [actionError, setRuntimeError] = useState('');
  const [runtimeLogs, setRuntimeLogs] = useState<CodingAgentLogTail | null>(null);
  const [detailsVisible, setDetailsVisible] = useState(false);
  const [logsVisible, setLogsVisible] = useState(false);
  const [providerAction, setProviderAction] = useState('');
  const [installTarget, setInstallTarget] = useState<CodingAgentVendorStatus>();
  const [showAllProviders, setShowAllProviders] = useState(false);
  const [expandedProvider, setExpandedProvider] = useState('');
  const visibleProviders = runtime?.providers.filter((provider) => (
    showAllProviders || provider.installed || provider.login_state === 'signed_in'
  )) ?? [];
  const hiddenProviderCount = (runtime?.providers.length ?? 0) - visibleProviders.length;
  const pollingInterval = runtime?.operation?.in_progress ? 2500 : 5000;
  const logPath = runtime?.t3_code.log_path;
  const logInterval = runtime?.operation?.in_progress ? 2500 : 10000;
  const [loadError, setLoadError] = useState('');
  useEffect(() => {
    if (runtimeAction || providerAction) return;
    let disposed = false;
    const stop = pollWhileVisible(async () => {
      try {
        const next = await readCodingAgentRuntime();
        if (disposed) return;
        setRuntime(next);
        setLoadError('');
      } catch (cause) {
        if (!disposed) setLoadError(cause instanceof Error ? cause.message : t('tools.codingAgent.runtimeLoadFailed'));
      } finally {
        if (!disposed) setRuntimeLoading(false);
      }
    }, pollingInterval, runtimeLoading);
    return () => { disposed = true; stop(); };
  }, [pollingInterval, providerAction, runtimeAction, runtimeLoading, t]);

  useEffect(() => {
    if (!logsVisible) return;
    let disposed = false;
    const stop = pollWhileVisible(async () => {
      try {
        const logs = await readCodingAgentLogs(200);
        if (!disposed) setRuntimeLogs(logs);
      } catch (cause) {
        if (!disposed) setRuntimeLogs({
          path: logPath ?? '',
          lines: [cause instanceof Error ? cause.message : t('tools.codingAgent.runtimeActionFailed')],
        });
      }
    }, logInterval);
    return () => { disposed = true; stop(); };
  }, [logInterval, logPath, logsVisible, t]);

  const runAction = useCallback(async (request: () => Promise<CodingAgentRuntimeStatus>, target?: CodingAgentVendorStatus) => {
    setInstallTarget(target);
    setRuntimeError('');
    try {
      setRuntime(await request());
      setLoadError('');
    } catch (cause) {
      setRuntimeError(cause instanceof Error ? cause.message : t('tools.codingAgent.runtimeActionFailed'));
    } finally {
      setRuntimeAction('');
      setProviderAction('');
    }
  }, [t]);

  function handleRuntimeAction(action: keyof typeof runtimeActions) {
    if (operationBusy) return;
    if (action === 'install' && !window.confirm(t('tools.codingAgent.runtimeInstallConfirm'))) return;
    if (action === 'update' && !window.confirm(t('tools.codingAgent.runtimeUpdateConfirm'))) return;
    if (action === 'stop' && !window.confirm(t('tools.codingAgent.runtimeStopConfirm'))) return;
    setRuntimeAction(action);
    return runAction(runtimeActions[action]);
  }

  const setupPending = useRef(false);
  const started = useRef(onStarted);
  started.current = onStarted;
  useImperativeHandle(setupRef, () => () => {
    if (operationBusy || !runtime) return;
    if (!runtime.t3_code.installed && !window.confirm(t('tools.codingAgent.runtimeInstallConfirm'))) return;
    setupPending.current = true;
    const action = runtime.t3_code.installed ? 'start' : 'install';
    setRuntimeAction(action);
    void runAction(runtimeActions[action]);
  });
  useEffect(() => {
    if (!setupPending.current || runtimeAction || !runtime || runtime.operation?.in_progress) return;
    if (actionError || runtime.operation?.error || !runtime.t3_code.installed) {
      setupPending.current = false;
    } else if (runtime.t3_code.running) {
      setupPending.current = false;
      started.current();
    } else {
      setRuntimeAction('start');
      void runAction(runtimeActions.start);
    }
  }, [runtime, runtimeAction, actionError, runAction]);

  function handleProviderAction(action: keyof typeof providerActions, provider: CodingAgentVendorStatus) {
    if (operationBusy) return;
    if (action === 'login' && !provider.installed) return;
    if (action === 'login' && !provider.login_supported) return openT3(t3?.providers_url ?? '');
    const prompts = {
      login: 'tools.codingAgent.providerLoginConfirm',
      logout: 'tools.codingAgent.providerLogoutConfirm',
      install: 'tools.codingAgent.runtimeProviderInstallConfirm',
    };
    if (!window.confirm(t(prompts[action], { name: provider.display_name, command: provider.install_hint }))) return;
    setProviderAction(`${action}:${provider.driver_kind}`);
    return runAction(() => providerActions[action](provider.driver_kind), action === 'install' ? provider : undefined);
  }

  const runtimeError = actionError || (!runtime && loadError);
  const t3 = runtime?.t3_code;
  const operation = runtime?.operation ?? null;
  const operationBusy = Boolean(runtimeAction || providerAction || operation?.in_progress);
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
      done: Boolean(capabilities?.providers.some(p => !p.constraints?.length && p.models.length)),
    },
    { label: t('tools.codingAgent.runtimeStepProject'), done: (capabilities?.projects.length ?? 0) > 0 },
    { label: t('tools.codingAgent.runtimeStepEnabled'), done: enabled },
  ];
  const pendingSteps = onboardingSteps.filter(step => !step.done);
  const completedStepCount = onboardingSteps.length - pendingSteps.length;
  const owner = t3?.running ? t(t3.managed ? 'tools.codingAgent.runtimeManaged' : 'tools.codingAgent.runtimeExternal') : null;
  const version = t3?.version?.replace(/^t3\s+/i, '');
  const latest = t3?.latest_version?.replace(/^t3\s+/i, '');

  return (
    <>
      <details className="settings-card basic-settings-card coding-agent-runtime-card coding-agent-collapsible-card" onToggle={event => { if (!event.currentTarget.open) { hidePairing(); setLogsVisible(false); } }}>
        <summary className="coding-agent-card-summary">
          <Cpu size={17} /><strong>{t('tools.codingAgent.runtimeTitle')}</strong>
          <span className={`coding-agent-chip ${t3?.running ? 'is-ok' : 'is-muted'}`}>{runtimeState}</span>
          {owner && <span className="coding-runtime-owner">{owner}</span>}
        </summary>
        <div className="card-body">
          {runtime && !runtime.supported && <p className="mcp-error-line"><AlertCircle size={15} />{t('tools.codingAgent.runtimeUnsupported')}</p>}
          {t3 && (
            <div className="coding-agent-runtime-summary">
              <div className="coding-runtime-versions">
                {version && <span>{t('tools.codingAgent.runtimeVersion')} <strong>{version}</strong></span>}
                {latest && latest !== version && <span>{t('tools.codingAgent.runtimeAvailableVersion')} <strong>{latest}</strong></span>}
              </div>
              <div className="coding-agent-action-group">
                {!t3?.installed ? (
                  <>
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={() => void handleRuntimeAction('install')}
                      disabled={operationBusy || !runtime?.supported || runtime?.t3_code.install_supported === false}
                      icon={operationBusy ? <RefreshCw size={15} className="is-spinning" /> : <Download size={15} />}
                    >
                      {runtimeAction === 'install' ? t('tools.codingAgent.runtimeInstalling') : t('tools.codingAgent.runtimeInstall')}
                    </Button>
                    <Button
                      size="sm"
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
                        size="sm"
                        variant="danger"
                        onClick={() => void handleRuntimeAction('stop')}
                        disabled={operationBusy}
                        icon={runtimeAction === 'stop' ? <RefreshCw size={15} className="is-spinning" /> : <Square size={14} />}
                      >
                        {runtimeAction === 'stop' ? t('tools.codingAgent.runtimeStopping') : t('tools.codingAgent.runtimeStop')}
                      </Button>
                    ) : !t3.running ? (
                      <Button
                        size="sm"
                        variant="primary"
                        onClick={() => void handleRuntimeAction('start')}
                        disabled={operationBusy}
                        icon={runtimeAction === 'start' ? <RefreshCw size={15} className="is-spinning" /> : <Play size={15} />}
                      >
                        {runtimeAction === 'start' ? t('tools.codingAgent.runtimeStarting') : t('tools.codingAgent.runtimeStart')}
                      </Button>
                    ) : null}
                    <Button
                      size="sm"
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
                    {t3.running && (
                      <Button
                        size="sm"
                        variant="primary"
                        onClick={() => openT3(t3.web_url)}
                        title={t('tools.codingAgent.runtimeOpenHint')}
                        icon={<ExternalLink size={15} />}
                      >
                        {t('tools.codingAgent.runtimeOpen')}
                      </Button>
                    )}
                  </>
                )}
              </div>
            </div>
          )}
          <div className="coding-runtime-toolbar">
            {t3?.installed && (
              <Button
                size="sm"
                variant="ghost"
                aria-expanded={detailsVisible}
                aria-controls="coding-runtime-details"
                onClick={() => setDetailsVisible(value => !value)}
                icon={detailsVisible ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
              >
                {t('tools.codingAgent.runtimeTechnicalDetails')}
              </Button>
            )}
            <div className="coding-agent-action-group">
              <Button
                size="sm"
                variant="ghost"
                onClick={() => void handleRuntimeAction('refresh')}
                disabled={operationBusy}
                icon={<RefreshCw size={14} className={runtimeAction === 'refresh' ? 'is-spinning' : undefined} />}
              >
                {t('tools.codingAgent.runtimeRefresh')}
              </Button>
              {t3?.running && (
                <Button size="sm" variant="ghost" onClick={() => openT3(t3.access_url)}
                  title={t('tools.codingAgent.runtimeAccessHint')} icon={<ShieldCheck size={14} />}>
                  {t('tools.codingAgent.runtimeAccess')}
                </Button>
              )}
              <Button
                size="sm"
                variant="ghost"
                aria-expanded={logsVisible}
                onClick={() => setLogsVisible(value => !value)}
                icon={<Terminal size={14} />}
              >
                {t(logsVisible ? 'tools.codingAgent.runtimeHideLogs' : 'tools.codingAgent.runtimeShowLogs')}
              </Button>
            </div>
          </div>
          {t3?.installed && (
            <dl id="coding-runtime-details" className="coding-runtime-details" hidden={!detailsVisible}>
              {owner && (
                <>
                  <dt className="coding-runtime-process">{t('tools.codingAgent.runtimeProcess')}</dt>
                  <dd className="coding-runtime-process">{owner}</dd>
                </>
              )}
              {t3.executable && <><dt>{t('tools.codingAgent.runtimePath')}</dt><dd><code>{t3.executable}</code></dd></>}
              {t3.pid != null && <><dt>{t('tools.codingAgent.runtimePid')}</dt><dd><code>{t3.pid}</code></dd></>}
              {t3.mcp_url && <><dt>{t('tools.codingAgent.mcpUrl')}</dt><dd><code>{t3.mcp_url}</code></dd></>}
            </dl>
          )}
          {t3 && !t3.installed ? (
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
              </div>
              <pre>{runtimeLogs?.lines.length ? runtimeLogs.lines.join('\n') : t('tools.codingAgent.runtimeNoLogs')}</pre>
            </div>
          ) : null}
          {t3?.pairing_available || t3?.pairing_token || t3?.pairing_url ? (
            <details className="coding-agent-pairing" onToggle={event => { if (!event.currentTarget.open) hidePairing(); }}>
              <summary className="coding-agent-pairing__summary">
                <KeyRound size={15} />
                <strong>{t('tools.codingAgent.pairingTitle')}</strong>
                <span>{t('tools.codingAgent.pairingDesc')}</span>
              </summary>
              <div className="coding-agent-pairing__body">
                <code className="coding-agent-pairing__token">
                  {pairing ? pairing.pairing_token : '••••••'}
                </code>
                <div className="coding-agent-pairing__actions">
                  <Button type="button" size="sm" variant="ghost" onClick={() => pairing ? hidePairing() : void revealPairing()}>{t(pairing ? 'tools.codingAgent.hide' : 'tools.codingAgent.reveal')}</Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="secondary"
                    disabled={!pairing?.pairing_token}
                    onClick={() => void pairingTokenClipboard.copy(pairing?.pairing_token ?? '')}
                    icon={pairingTokenClipboard.copied ? <Check size={14} /> : <Copy size={14} />}
                  >
                    {pairingTokenClipboard.copied
                      ? t('tools.codingAgent.pairingCopied')
                      : t('tools.codingAgent.pairingCopyToken')}
                  </Button>
                  {pairing?.pairing_url ? (
                    <Button
                      type="button"
                      size="sm"
                      onClick={() => openT3(pairing?.pairing_url ?? '')}
                      icon={<ExternalLink size={14} />}
                    >
                      {t('tools.codingAgent.pairingOpen')}
                    </Button>
                  ) : null}
                  {pairing?.pairing_url ? (
                    <IconButton
                      type="button"
                      variant="ghost"
                      size="sm"
                      onClick={() => void pairingUrlClipboard.copy(pairing?.pairing_url ?? '')}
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
          {runtime && (
            <details className="coding-agent-checklist">
              <summary className="coding-agent-checklist-title">
                <ListChecks size={15} />
                <span>{t('tools.codingAgent.runtimeFirstRun')}</span>
                <span className="coding-agent-checklist-progress">{completedStepCount}/{onboardingSteps.length}</span>
                {pendingSteps.length > 0 && (
                  <span className="coding-check-next">{t('tools.codingAgent.runtimeStepTodo')} · {pendingSteps[0].label}</span>
                )}
              </summary>
              <ul className="coding-agent-checklist-grid">
                {onboardingSteps.map(step => (
                  <li key={step.label} className={`coding-agent-checklist-item${step.done ? ' is-done' : ''}`}>
                    {step.done ? <CircleCheck size={14} aria-label={t('tools.codingAgent.runtimeStepDone')} />
                      : <CircleOff size={14} aria-label={t('tools.codingAgent.runtimeStepTodo')} />}
                    {step.label}
                  </li>
                ))}
              </ul>
            </details>
          )}
        </div>
      </details>
      <details className="settings-card basic-settings-card coding-agent-providers-card coding-agent-collapsible-card">
        <summary className="coding-agent-card-summary"><Package size={17} /><strong>{t('tools.codingAgent.providersTitle')}</strong></summary>
        <div className="card-body">
          <div className="coding-agent-provider-intro">
            <p className="coding-agent-provider-note">{t('tools.codingAgent.providersDesc')}</p>
            {t3?.running && (
              <Button size="sm" variant="ghost" icon={<ExternalLink size={14} />} onClick={() => openT3(t3.providers_url)}>
                {t('tools.codingAgent.providerSettings')}
              </Button>
            )}
          </div>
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
            const canUpdate = provider.install_supported && provider.update_available === true;
            const target = installTarget?.driver_kind === provider.driver_kind ? installTarget : undefined;
            const finished = !installingProvider && operation?.kind === 'install_provider'
              && operation.provider === provider.driver_kind && !operation.in_progress;
            const installError = (target && actionError) || (finished && operation.error);
            const result = finished && target && !installError
              ? !provider.installed || !provider.version ? t('tools.codingAgent.providerVersionUnknown')
                : !target.installed ? t('tools.codingAgent.providerInstalled')
                : target.version === provider.version ? t('tools.codingAgent.providerVersionUnchanged')
                : t('tools.codingAgent.providerUpdated')
              : '';
            const expanded = expandedProvider === provider.driver_kind;
            const detailsId = `coding-provider-${provider.driver_kind}`;
            const signedIn = provider.login_state === 'signed_in';
            const canLogin = provider.installed && provider.login_supported && !signedIn;
            const status = !provider.installed ? t('tools.codingAgent.providerNotInstalled')
              : signedIn ? t('tools.codingAgent.providerSignedIn')
              : provider.login_state === 'signed_out' ? t('tools.codingAgent.providerSignedOut')
              : t('tools.codingAgent.providerInstalled');
            const sourceLabel = provider.source === 't3_managed'
              ? t('tools.codingAgent.providerSourceT3')
              : provider.source === 'vscode'
                ? t('tools.codingAgent.providerSourceVscode')
                : t('tools.codingAgent.providerSourcePath');
            return (
              <div className="coding-agent-provider-row" role="group" aria-label={provider.display_name} key={provider.driver_kind}>
                <div className="coding-agent-provider-main">
                  <div className="coding-agent-provider-title">
                    <strong>{provider.display_name}</strong>
                    <span className={`coding-agent-chip ${signedIn ? 'is-ok' : canLogin ? 'is-warn' : 'is-muted'}`}>
                      {status}
                    </span>
                  </div>
                  {(provider.version || result) && <span className="coding-agent-provider-note" role={result ? 'status' : undefined}>
                    {[provider.version, result].filter(Boolean).join(' · ')}
                  </span>}
                  {installError && <p className="coding-agent-operation is-error" role="alert">
                    {t('tools.codingAgent.runtimeOperationFailed', { error: installError })}
                  </p>}
                  {provider.login_detail && <p className="coding-agent-provider-note">{provider.login_detail}</p>}
                </div>
                <div className="coding-agent-provider-actions">
                  {(!provider.installed || canUpdate || installingProvider) && (
                    <Button
                      variant={provider.installed ? 'secondary' : 'primary'}
                      size="sm"
                      title={canUpdate && provider.latest_version
                        ? t('tools.codingAgent.runtimeLatestVersion', { version: provider.latest_version }) : undefined}
                      onClick={() => void handleProviderAction('install', provider)}
                      disabled={providerBusy || operationBusy || !provider.install_supported}
                      icon={installingProvider ? <RefreshCw size={14} className="is-spinning" /> : <Download size={14} />}
                    >
                      {installingProvider ? t((target ?? provider).installed ? 'tools.codingAgent.runtimeUpdating' : 'tools.codingAgent.providerInstallRunning')
                        : provider.installed ? t('tools.codingAgent.providerUpdate') : t('tools.codingAgent.providerInstall')}
                    </Button>
                  )}
                  {canLogin && (
                    <Button
                      variant="primary"
                      size="sm"
                      onClick={() => void handleProviderAction('login', provider)}
                      disabled={providerBusy || operationBusy}
                      icon={signingInProvider ? <RefreshCw size={14} className="is-spinning" /> : <KeyRound size={14} />}
                    >
                      {signingInProvider ? t('tools.codingAgent.providerSigningIn') : t('tools.codingAgent.providerLogin')}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-expanded={expanded}
                    aria-controls={detailsId}
                    onClick={() => setExpandedProvider(expanded ? '' : provider.driver_kind)}
                    icon={expanded ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
                  >
                    {t('tools.codingAgent.providerDetails')}
                  </Button>
                </div>
                <div className="coding-agent-provider-details" id={detailsId} hidden={!expanded}>
                  <div className="coding-agent-provider-main">
                    {provider.source && <span className="coding-agent-provider-note">{t('tools.codingAgent.providerSource')} · {sourceLabel}</span>}
                    {provider.executable && (
                      <div className="coding-agent-provider-path-row">
                        <FolderOpen size={13} />
                        <code className="coding-agent-path">{provider.executable}</code>
                      </div>
                    )}
                    {!provider.install_supported && <p className="coding-agent-provider-note">{t('tools.codingAgent.providerInstallUnsupported')}</p>}
                    {!provider.installed && provider.install_hint && (
                      <code className="coding-agent-path">{t('tools.codingAgent.runtimeInstallHint', { command: provider.install_hint })}</code>
                    )}
                    {provider.installed && !provider.login_supported && provider.login_command && (
                      <p className="coding-agent-provider-note">{t('tools.codingAgent.providerLoginHint', { command: provider.login_command })}</p>
                    )}
                  </div>
                  <div className="coding-agent-provider-actions">
                    <Button size="sm" variant="ghost" icon={<ExternalLink size={14} />} onClick={() => openT3(provider.docs_url)}>
                      {t('tools.codingAgent.providerOpenDocs')}
                    </Button>
                    {provider.installed && provider.logout_supported && signedIn && (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => void handleProviderAction('logout', provider)}
                        disabled={providerBusy || operationBusy}
                        icon={signingOutProvider ? <RefreshCw size={14} className="is-spinning" /> : <LogOut size={14} />}
                      >
                        {signingOutProvider ? t('tools.codingAgent.providerSigningOut') : t('tools.codingAgent.providerLogout')}
                      </Button>
                    )}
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
                aria-expanded={showAllProviders}
                icon={showAllProviders ? <ChevronUp size={14} /> : <ChevronDown size={14} />}
                onClick={() => setShowAllProviders((value) => !value)}
              >
                {showAllProviders
                  ? t('tools.codingAgent.providersShowConfigured')
                  : t('tools.codingAgent.providersShowAll', { count: hiddenProviderCount })}
              </Button>
            </div>
          ) : null}
        </div>
      </details>
    </>
  );
}
