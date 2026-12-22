import { useEffect, useState } from 'react';
import { AlertCircle, Check, CircleCheck, CircleOff, Copy, Cpu, Download, ExternalLink, FolderOpen, KeyRound, Link2, ListChecks, LogOut, Package, Play, RefreshCw, ShieldCheck, Square, Terminal } from 'lucide-react';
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
  activeServer?: McpServer;
  capabilities: CodingAgentCapabilities | null;
  authState: McpAuthState | null;
};

export function CodingAgentRuntime({ enabled, activeServer, capabilities, authState }: Props) {
  const { t } = useI18n();
  const pairingTokenClipboard = useClipboard();
  const pairingUrlClipboard = useClipboard();
  const [runtime, setRuntime] = useState<CodingAgentRuntimeStatus | null>(null);
  const [runtimeLoading, setRuntimeLoading] = useState(true);
  const [runtimeAction, setRuntimeAction] = useState('');
  const [actionError, setRuntimeError] = useState('');
  const [runtimeLogs, setRuntimeLogs] = useState<CodingAgentLogTail | null>(null);
  const [logsVisible, setLogsVisible] = useState(false);
  const [providerAction, setProviderAction] = useState('');
  const [showAllProviders, setShowAllProviders] = useState(false);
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

  async function runAction(request: () => Promise<CodingAgentRuntimeStatus>) {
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
  }

  function handleRuntimeAction(action: keyof typeof runtimeActions) {
    if (operationBusy) return;
    if (action === 'install' && !window.confirm(t('tools.codingAgent.runtimeInstallConfirm'))) return;
    if (action === 'update' && !window.confirm(t('tools.codingAgent.runtimeUpdateConfirm'))) return;
    if (action === 'stop' && !window.confirm(t('tools.codingAgent.runtimeStopConfirm'))) return;
    setRuntimeAction(action);
    return runAction(runtimeActions[action]);
  }

  function handleProviderAction(action: keyof typeof providerActions, provider: CodingAgentVendorStatus) {
    if (operationBusy) return;
    if (action === 'login' && !provider.installed) return;
    if (action === 'login' && !provider.login_supported) return openT3(t3?.providers_url ?? '');
    const prompts = {
      login: 'tools.codingAgent.providerLoginConfirm',
      logout: 'tools.codingAgent.providerLogoutConfirm',
      install: 'tools.codingAgent.runtimeProviderInstallConfirm',
    };
    if (!window.confirm(t(prompts[action], { name: provider.display_name }))) return;
    setProviderAction(`${action}:${provider.driver_kind}`);
    return runAction(() => providerActions[action](provider.driver_kind));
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
      done: (capabilities?.providers.length ?? 0) > 0
        || (runtime?.providers ?? []).some((provider) => provider.login_state === 'signed_in'),
    },
    { label: t('tools.codingAgent.runtimeStepProject'), done: (capabilities?.projects.length ?? 0) > 0 },
    { label: t('tools.codingAgent.runtimeStepEnabled'), done: enabled },
  ];
  const completedStepCount = onboardingSteps.filter((step) => step.done).length;

  return (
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
                onClick={() => setLogsVisible((visible) => !visible)}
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
                      onClick={() => void handleProviderAction('install', provider)}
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
                        onClick={() => void handleProviderAction('login', provider)}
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
                        onClick={() => void handleProviderAction('logout', provider)}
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
    </>
  );
}
