import '../../styles/features/llm-logs.css';
import '../../styles/features/monitor.css';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowDownToLine,
  ArrowLeft,
  ArrowUpFromLine,
  ChartColumn,
  CheckCircle2,
  CircleX,
  Database,
  ChevronDown,
  ChevronLeft,
  ChevronRight,
  Copy,
  FileText,
  Hash,
  RefreshCw,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import type {
  Agent,
  AppSettings,
  AvatarIcon,
  LlmLogAgentStat,
  LlmLogDetail,
  LlmLogEntry,
  LlmLogModelStat,
  LlmLogSummary,
  ModelProvider,
} from '../../types';
import {
  getLlmLog,
  listLlmLogs,
} from '../../api';
import { useSessionState } from '../../hooks/useSessionState';
import { useI18n } from '../../i18n';
import { useClipboard } from '../../hooks';
import {
  Button,
  Dialog,
  IconButton,
  ListItem,
  PaneHeader,
  Tabs,
  useFeedback,
} from '../../components/ui';
import { PanelShell } from '../../components/layout';
import { AvatarBadge } from '../../components/AvatarPicker';
import { formatLlmResponse, formatRawJson } from '../settings/llmLogFormatting';
import { agentDisplayName } from '../../components/AgentListItem';
import { userErrorMessage } from '../../utils/userError';
import {
  formatCompactNumber,
  formatCostValue,
  formatDateParts,
  formatSharePercent,
  formatSuccessRate,
  formatTokenCompact,
  formatTokenCount,
} from './monitorFormatting';
import {
  LatencyBadge,
  SplitValue,
  StatusBadge,
  calculateCostUsd,
  hasCostEstimate,
  isFailedRequest,
  resolveAgent,
  resolveAgentName,
} from './MonitorWidgets';

interface MonitorPanelProps {
  agents: Agent[];
  providers: ModelProvider[];
  settings: AppSettings;
  onSettingsSave: (settings: AppSettings) => Promise<AppSettings>;
  onOpenMain: () => void;
  onBackToList: () => void;
}

type Scope =
  | { kind: 'overview' }
  | { kind: 'agent'; agentKey: string; agentId: string; agentName: string }
  | { kind: 'model'; modelKey: string; providerName: string; modelId: string };

type AgentOption = {
  agentKey: string;
  agentId: string;
  agentName: string;
  requestCount: number;
  latestAt: string;
  avatarIcon: AvatarIcon;
  avatarColor: string;
  agent?: Agent;
};

type ModelOption = {
  modelKey: string;
  providerName: string;
  modelId: string;
  requestCount: number;
  latestAt: string;
};


const PAGE_SIZE_OPTIONS = [10, 20, 50] as const;
type PageSize = (typeof PAGE_SIZE_OPTIONS)[number];

type DateRangeKey = 'today' | '7d' | '30d';
type StatusFilter = 'all' | 'success' | 'error';
type RequestKindFilter = 'all' | 'compaction' | 'regular';

const DATE_RANGE_OPTIONS: DateRangeKey[] = ['today', '7d', '30d'];

const EMPTY_SUMMARY: LlmLogSummary = {
  request_count: 0,
  success_count: 0,
  error_count: 0,
  input_tokens: 0,
  output_tokens: 0,
  cache_read_tokens: 0,
  cache_write_tokens: 0,
  cost_usd: 0,
};

const EMPTY_KIND_SUMMARY = {
  all_count: 0,
  compaction_count: 0,
  regular_count: 0,
};

function startOfLocalDay(date: Date) {
  const next = new Date(date);
  next.setHours(0, 0, 0, 0);
  return next;
}

function addLocalDays(date: Date, days: number) {
  const next = new Date(date);
  next.setDate(next.getDate() + days);
  return next;
}

function rangeBounds(range: DateRangeKey): { since: string; until: string } {
  const todayStart = startOfLocalDay(new Date());
  const until = addLocalDays(todayStart, 1);
  if (range === 'today') {
    return { since: todayStart.toISOString(), until: until.toISOString() };
  }
  if (range === '7d') {
    return { since: addLocalDays(todayStart, -6).toISOString(), until: until.toISOString() };
  }
  return { since: addLocalDays(todayStart, -29).toISOString(), until: until.toISOString() };
}




function TokenCompact({
  value,
  className,
}: {
  value: number;
  className?: string;
}) {
  const { locale } = useI18n();
  return (
    <span className={className} title={formatCompactNumber(value, locale)}>
      {formatTokenCompact(value, locale)}
    </span>
  );
}


function buildPageItems(current: number, totalPages: number): Array<number | 'ellipsis'> {
  if (totalPages <= 7) {
    return Array.from({ length: totalPages }, (_, index) => index + 1);
  }
  const pages = new Set<number>([1, totalPages, current]);
  for (let page = current - 1; page <= current + 1; page += 1) {
    if (page >= 1 && page <= totalPages) pages.add(page);
  }
  if (current <= 3) {
    pages.add(2);
    pages.add(3);
    pages.add(4);
  }
  if (current >= totalPages - 2) {
    pages.add(totalPages - 1);
    pages.add(totalPages - 2);
    pages.add(totalPages - 3);
  }
  const sorted = [...pages].sort((a, b) => a - b);
  const items: Array<number | 'ellipsis'> = [];
  let previous = 0;
  for (const page of sorted) {
    if (previous && page - previous > 1) items.push('ellipsis');
    items.push(page);
    previous = page;
  }
  return items;
}


export function MonitorPanel({
  agents,
  providers,
  settings,
  onSettingsSave,
  onOpenMain,
  onBackToList,
}: MonitorPanelProps) {
  const { t, locale } = useI18n();
  const { toast } = useFeedback();
  const { copied, copy } = useClipboard(2000);

  const requestControllerRef = useRef<AbortController | null>(null);
  const detailControllerRef = useRef<AbortController | null>(null);
  const requestRef = useRef(0);
  const detailRequestRef = useRef(0);
  const costCache = useRef(new Map<string, { at: number; rows: Promise<LlmLogEntry[]>; controller: AbortController }>());
  const [loadError, setLoadError] = useState('');
  const [costCoverage, setCostCoverage] = useState({ sampled: 0, unknown: 0 });
  const [logs, setLogs] = useState<LlmLogEntry[]>([]);
  const [agentStats, setAgentStats] = useState<LlmLogAgentStat[]>([]);
  const [modelStats, setModelStats] = useState<LlmLogModelStat[]>([]);
  const [total, setTotal] = useState(0);
  const [summary, setSummary] = useState<LlmLogSummary>(EMPTY_SUMMARY);
  const [statusSummary, setStatusSummary] = useState<LlmLogSummary>(EMPTY_SUMMARY);
  const [kindSummary, setKindSummary] = useState(EMPTY_KIND_SUMMARY);
  const [scope, setScope] = useSessionState<Scope>('monitor-scope', { kind: 'overview' });
  const [statusFilter, setStatusFilter] = useSessionState<StatusFilter>('monitor-status', 'all');
  const [kindFilter, setKindFilter] = useSessionState<RequestKindFilter>('monitor-kind', 'all');
  const [dateRange, setDateRange] = useSessionState<DateRangeKey>('monitor-range', 'today');
  const [isLoading, setIsLoading] = useState(true);
  const [page, setPage] = useSessionState('monitor-page', 1);
  const [pageSize, setPageSize] = useSessionState<PageSize>('monitor-page-size', 10);
  const [selectedLog, setSelectedLog] = useState<LlmLogDetail | null>(null);
  const [activeTab, setActiveTab] = useState<'request' | 'response'>('request');
  const [isDetailLoading, setIsDetailLoading] = useState(false);
  const [pendingDetailNavigation, setPendingDetailNavigation] = useState<{ direction: -1 | 1; page: number } | null>(null);
  const [isSavingToggle, setIsSavingToggle] = useState(false);

  const agentById = useMemo(() => {
    const map = new Map<string, Agent>();
    for (const agent of agents) map.set(agent.id, agent);
    return map;
  }, [agents]);

  const agentByName = useMemo(() => {
    const map = new Map<string, Agent>();
    for (const agent of agents) map.set(agent.name, agent);
    return map;
  }, [agents]);

  const loadData = useCallback(async () => {
    const requestId = ++requestRef.current;
    requestControllerRef.current?.abort();
    const controller = new AbortController();
    requestControllerRef.current = controller;
    setIsLoading(true);
    try {
      const offset = (page - 1) * pageSize;
      const { since, until } = rangeBounds(dateRange);
      const filter = {
        agentId: scope.kind === 'agent' ? (scope.agentId || undefined) : undefined,
        agentName: scope.kind === 'agent' ? scope.agentName : undefined,
        providerName: scope.kind === 'model' ? scope.providerName : undefined,
        modelId: scope.kind === 'model' ? scope.modelId : undefined,
        since,
        until,
        status: statusFilter === 'all' ? undefined : statusFilter,
        isCompaction: kindFilter === 'all' ? undefined : kindFilter === 'compaction',
      };
      const pageData = await listLlmLogs({
        offset,
        limit: pageSize,
        ...filter,
      }, controller.signal);
      if (requestId !== requestRef.current) return;
      const baseSummary = pageData.summary ?? EMPTY_SUMMARY;
      const cacheKey = JSON.stringify(filter);
      let cached = costCache.current.get(cacheKey);
      if (!cached || Date.now() - cached.at > 15_000) {
        cached?.controller.abort();
        const costController = new AbortController();
        const rows = pageData.total > pageData.items.length
          ? listLlmLogs({ offset: 0, limit: Math.min(Math.max(pageData.total, 1), 1000), ...filter }, costController.signal).then((result) => result.items)
          : Promise.resolve(pageData.items);
        cached = { at: Date.now(), rows, controller: costController };
        costCache.current.set(cacheKey, cached);
        if (costCache.current.size > 4) {
          const oldest = costCache.current.keys().next().value!;
          costCache.current.get(oldest)?.controller.abort();
          costCache.current.delete(oldest);
        }
        void rows.catch(() => { if (costCache.current.get(cacheKey) === cached) costCache.current.delete(cacheKey); });
      }
      const [costRows, unfilteredPage] = await Promise.all([
        cached.rows,
        statusFilter === 'all' ? Promise.resolve(pageData) : listLlmLogs({ offset: 0, limit: 1, ...filter, status: undefined }, controller.signal),
      ]);
      if (requestId !== requestRef.current) return;
      let estimatedCost = 0;
      let unknown = 0;
      for (const log of costRows) {
        if (isFailedRequest(log.raw_status, log.error)) continue;
        if (hasCostEstimate(log, providers)) estimatedCost += calculateCostUsd(log, providers);
        else unknown += 1;
      }
      setLogs(pageData.items);
      setTotal(pageData.total);
      setAgentStats(pageData.agent_stats ?? []);
      setModelStats(pageData.model_stats ?? []);
      setKindSummary(pageData.kind_summary ?? EMPTY_KIND_SUMMARY);
      setStatusSummary(unfilteredPage.summary ?? baseSummary);
      setSummary({ ...baseSummary, cost_usd: estimatedCost });
      setCostCoverage({ sampled: costRows.length, unknown });
      setLoadError('');

      const maxPage = Math.max(1, Math.ceil(pageData.total / pageSize) || 1);
      if (page > maxPage) setPage(maxPage);
    } catch (cause) {
      if (requestId === requestRef.current) setLoadError(userErrorMessage(cause, { summary: t('llmLogs.loadFailed'), recovery: t('error.retryConnection') }));
    } finally {
      if (requestId === requestRef.current) setIsLoading(false);
    }
  }, [dateRange, kindFilter, page, pageSize, providers, scope, statusFilter, t, setPage]);

  useEffect(() => {
    void loadData();
  }, [loadData]);

  useEffect(() => () => { ++requestRef.current; ++detailRequestRef.current; requestControllerRef.current?.abort(); detailControllerRef.current?.abort(); costCache.current.forEach((cached) => cached.controller.abort()); costCache.current.clear(); }, []);

  const handleViewPayload = useCallback(async (logId: string, hasPayload: boolean) => {
    if (!hasPayload) return;
    const requestId = ++detailRequestRef.current;
    detailControllerRef.current?.abort();
    const controller = new AbortController();
    detailControllerRef.current = controller;
    setIsDetailLoading(true);
    try {
      const detail = await getLlmLog(logId, controller.signal);
      if (requestId !== detailRequestRef.current) return;
      if (!detail.raw_request && !detail.raw_response && !detail.error) {
        toast.error(t('llmLogs.payloadUnavailable'));
        return;
      }
      setSelectedLog(detail);
      setActiveTab('request');
    } catch (cause) {
      if (requestId !== detailRequestRef.current) return;
      toast.error(userErrorMessage(cause, {
        summary: t('llmLogs.payloadLoadFailed'),
        recovery: t('error.retryConnection'),
      }));
    } finally {
      if (requestId === detailRequestRef.current) setIsDetailLoading(false);
    }
  }, [t, toast]);

  useEffect(() => {
    if (!pendingDetailNavigation || !selectedLog || isLoading || page !== pendingDetailNavigation.page) return;
    const targetIndex = pendingDetailNavigation.direction === -1 ? logs.length - 1 : 0;
    const target = logs[targetIndex];
    if (!target) return;
    setPendingDetailNavigation(null);
    void handleViewPayload(target.id, Boolean(target.has_payload));
  }, [handleViewPayload, isLoading, logs, page, pendingDetailNavigation, selectedLog]);

  const agentOptions = useMemo(() => {
    return agentStats
      .map((stat) => {
        const agent = (stat.agent_id ? agentById.get(stat.agent_id) : undefined)
          ?? agentByName.get(stat.agent_name);
        const agentName = agent
          ? agentDisplayName(agent, t)
          : (stat.agent_name || t('llmLogs.unknownAgent'));
        return {
          agentKey: stat.agent_key,
          agentId: agent?.id || stat.agent_id || '',
          agentName,
          requestCount: stat.request_count,
          latestAt: stat.latest_at,
          avatarIcon: agent?.avatar_icon ?? 'bot',
          avatarColor: agent?.avatar_color ?? '#64748b',
          agent,
        } satisfies AgentOption;
      })
      .sort((a, b) => b.latestAt.localeCompare(a.latestAt));
  }, [agentById, agentByName, agentStats, t]);

  const modelOptions = useMemo(() => {
    return modelStats
      .map((stat) => ({
        modelKey: stat.model_key,
        providerName: stat.provider_name,
        modelId: stat.model_id,
        requestCount: stat.request_count,
        latestAt: stat.latest_at,
      } satisfies ModelOption))
      .sort((a, b) => b.latestAt.localeCompare(a.latestAt));
  }, [modelStats]);

  const totalPages = Math.max(1, Math.ceil(total / pageSize) || 1);
  const rangeStart = total === 0 ? 0 : (page - 1) * pageSize + 1;
  const rangeEnd = total === 0 ? 0 : Math.min(page * pageSize, total);
  const pageItems = useMemo(() => buildPageItems(page, totalPages), [page, totalPages]);

  const truncationMarker = t('llmLogs.truncationMarker');
  const formattedResponse = useMemo(() => (
    selectedLog?.raw_response ? formatLlmResponse(selectedLog.raw_response, truncationMarker) : null
  ), [selectedLog?.raw_response, truncationMarker]);

  async function handleToggleLogging(enabled: boolean) {
    setIsSavingToggle(true);
    try {
      await onSettingsSave({ ...settings, llm_log_enabled: enabled });
    } catch (cause) {
      toast.error(userErrorMessage(cause, {
        summary: t('llmLogs.saveLoggingFailed'),
        recovery: t('error.retryConnection'),
      }));
    } finally {
      setIsSavingToggle(false);
    }
  }

  const selectedLogIndex = selectedLog
    ? logs.findIndex((log) => log.id === selectedLog.id)
    : -1;
  const canGoPrevious = selectedLogIndex > 0 || (selectedLogIndex === 0 && page > 1);
  const canGoNext = selectedLogIndex >= 0 && (
    selectedLogIndex < logs.length - 1 || page < totalPages
  );

  function handleNavigateDetail(direction: -1 | 1) {
    if (selectedLogIndex < 0) return;
    const target = logs[selectedLogIndex + direction];
    if (target) {
      void handleViewPayload(target.id, Boolean(target.has_payload));
      return;
    }
    const targetPage = page + direction;
    if (targetPage < 1 || targetPage > totalPages) return;
    setIsLoading(true);
    setPendingDetailNavigation({ direction, page: targetPage });
    setPage(targetPage);
  }

  function handleCopy() {
    const text = activeTab === 'request'
      ? formatRawJson(selectedLog?.raw_request, truncationMarker)
      : (selectedLog?.raw_response
        ? (formattedResponse?.formatted || formatRawJson(selectedLog.raw_response, truncationMarker))
        : selectedLog?.error || '');
    if (!text) return;
    void copy(text);
  }

  function selectOverview() {
    setScope({ kind: 'overview' });
    setStatusFilter('all');
    setKindFilter('all');
    setPage(1);
    onOpenMain();
  }

  function selectStatus(nextStatus: Exclude<StatusFilter, 'all'>) {
    setStatusFilter(nextStatus);
    setPage(1);
    onOpenMain();
  }

  function selectKind(nextKind: Exclude<RequestKindFilter, 'all'>) {
    setKindFilter((current) => current === nextKind ? 'all' : nextKind);
    setPage(1);
    onOpenMain();
  }

  function selectAgent(option: AgentOption) {
    setScope({
      kind: 'agent',
      agentKey: option.agentKey,
      agentId: option.agentId,
      agentName: option.agentName,
    });
    setPage(1);
    onOpenMain();
  }

  function selectModel(option: ModelOption) {
    setScope({
      kind: 'model',
      modelKey: option.modelKey,
      providerName: option.providerName,
      modelId: option.modelId,
    });
    setPage(1);
    onOpenMain();
  }

  const baseTitle = scope.kind === 'overview'
    ? t('llmLogs.allRequests')
    : scope.kind === 'agent'
      ? scope.agentName
      : <span className="mono">{scope.modelId}</span>;

  const statusTitle = statusFilter === 'success'
    ? t('llmLogs.successRequests')
    : statusFilter === 'error'
      ? t('llmLogs.errorRequests')
      : null;
  const kindTitle = kindFilter === 'compaction'
    ? t('llmLogs.compactionRequests')
    : kindFilter === 'regular'
      ? t('llmLogs.regularRequests')
      : null;

  const mainTitle = (
    <span className="monitor-page-title">
      <span>{baseTitle}</span>
      {statusTitle ? (
        <span className={`monitor-status-scope-badge is-${statusFilter}`}>
          {statusFilter === 'success' ? <CheckCircle2 size={15} /> : <CircleX size={15} />}
          {statusTitle}
        </span>
      ) : null}
      {kindTitle ? (
        <span className="monitor-status-scope-badge is-warning">
          <Sparkles size={15} />
          {kindTitle}
        </span>
      ) : null}
    </span>
  );

  const mainDescription = scope.kind === 'overview'
    ? t('llmLogs.overviewDesc')
    : scope.kind === 'agent'
      ? t('llmLogs.agentRequests')
      : (
        <span className="monitor-scope-model-meta">
          <span>{t('llmLogs.modelRequests')}</span>
          <span aria-hidden="true">·</span>
          <span>
            {t('llmLogs.provider')}：<strong>{scope.providerName}</strong>
          </span>
        </span>
      );

  return (
    <>
      <PanelShell
        className="monitor-panel"
        sidebar={(
          <div className="context-pane monitor-list-pane" aria-label={t('llmLogs.navTitle')}>
        <PaneHeader
          className="mobile-pane-header"
          title={t('llmLogs.navTitle')}
        />
        <div className="list-stack monitor-scope-list">
          <ListItem
            type="button"
            active={scope.kind === 'overview'}
            title={t('llmLogs.overview')}
            subtitle={t('llmLogs.requestCount', {
              count: agentStats.reduce((sum, item) => sum + item.request_count, 0),
            })}
            leading={<ChartColumn size={18} />}
            onClick={selectOverview}
          />

          <div className="monitor-section-label">{t('llmLogs.byStatus')}</div>
          <ListItem
            className="monitor-status-scope-item is-success"
            type="button"
            active={statusFilter === 'success'}
            title={t('llmLogs.successRequests')}
            subtitle={t('llmLogs.requestCount', { count: statusSummary.success_count })}
            leading={<CheckCircle2 size={18} />}
            onClick={() => selectStatus('success')}
          />
          <ListItem
            className="monitor-status-scope-item is-error"
            type="button"
            active={statusFilter === 'error'}
            title={t('llmLogs.errorRequests')}
            subtitle={t('llmLogs.requestCount', { count: statusSummary.error_count })}
            leading={<CircleX size={18} />}
            onClick={() => selectStatus('error')}
          />

          <div className="monitor-section-label">{t('llmLogs.byRequestKind')}</div>
          <ListItem
            className="monitor-status-scope-item is-success"
            type="button"
            active={kindFilter === 'compaction'}
            title={t('llmLogs.compactionRequests')}
            subtitle={t('llmLogs.requestCount', { count: kindSummary.compaction_count })}
            leading={<Sparkles size={18} />}
            onClick={() => selectKind('compaction')}
          />
          <ListItem
            className="monitor-status-scope-item"
            type="button"
            active={kindFilter === 'regular'}
            title={t('llmLogs.regularRequests')}
            subtitle={t('llmLogs.requestCount', { count: kindSummary.regular_count })}
            leading={<Database size={18} />}
            onClick={() => selectKind('regular')}
          />

          <div className="monitor-section-label">{t('llmLogs.byAgent')}</div>
          {agentOptions.length === 0 ? (
            <p className="muted centered monitor-empty-hint">{t('llmLogs.agentEmpty')}</p>
          ) : (
            agentOptions.map((option) => (
              <ListItem
                key={option.agentKey}
                type="button"
                active={scope.kind === 'agent' && scope.agentKey === option.agentKey}
                title={(
                  <span className="agent-list-title">
                    <span>{option.agentName}</span>
                    {option.agent?.is_builtin ? (
                      <span className="mini-status-badge">
                        <ShieldCheck size={12} />
                        {t('agentConfig.builtinBadge')}
                      </span>
                    ) : null}
                  </span>
                )}
                subtitle={t('llmLogs.requestCount', { count: option.requestCount })}
                leading={(
                  <AvatarBadge
                    icon={option.avatarIcon}
                    color={option.avatarColor}
                    size={16}
                  />
                )}
                onClick={() => selectAgent(option)}
              />
            ))
          )}

          <div className="monitor-section-label">{t('llmLogs.byModel')}</div>
          {modelOptions.length === 0 ? (
            <p className="muted centered monitor-empty-hint">{t('llmLogs.modelEmpty')}</p>
          ) : (
            <div className="monitor-model-scope-list" role="list">
              {modelOptions.map((option) => {
                const active = scope.kind === 'model' && scope.modelKey === option.modelKey;
                return (
                  <div key={option.modelKey} className="monitor-model-scope-item" role="listitem">
                    <button
                      type="button"
                      className={`monitor-model-scope-card${active ? ' is-active' : ''}`}
                      title={`${option.providerName} · ${option.modelId}`}
                      aria-pressed={active}
                      onClick={() => selectModel(option)}
                    >
                      <span className="monitor-model-scope-card-top">
                        <span className="monitor-model-scope-provider">{option.providerName}</span>
                        <span className="monitor-model-scope-count">
                          {t('llmLogs.requestCount', { count: option.requestCount })}
                        </span>
                      </span>
                      <span className="monitor-model-scope-model mono">{option.modelId}</span>
                    </button>
                  </div>
                );
              })}
            </div>
          )}
        </div>
          </div>
        )}
        main={(
          <div className="main-pane config-main monitor-main" aria-label={t('llmLogs.navTitle')}>
        <PaneHeader
          variant="page"
          leading={(
            <Button
              className="main-back-button"
              variant="ghost"
              type="button"
              onClick={onBackToList}
              icon={<ArrowLeft size={17} />}
            >
              {t('common.back')}
            </Button>
          )}

          title={mainTitle}
          description={mainDescription}
          actions={(
            <span className="monitor-header-hint" title={t('llmLogs.dashboardHint')}>
              {t('llmLogs.dashboardHint')}
            </span>
          )}
        />

        {loadError ? <div className="page-recovery" role="alert"><span>{loadError}</span><Button onClick={() => void loadData()}>{t('common.retry')}</Button></div> : null}
        <section aria-busy={isLoading} className="monitor-dashboard form-card" aria-label={t('llmLogs.metrics')}>
          <div className="monitor-metric-grid">
            <article className="monitor-metric-card is-controls">
              <div className="monitor-metric-head">
                <span className="monitor-metric-label">{t('llmLogs.rangeLabel')}</span>
              </div>
              <div className="monitor-range-group" role="group" aria-label={t('llmLogs.rangeLabel')}>
                {DATE_RANGE_OPTIONS.map((key) => (
                  <button
                    key={key}
                    type="button"
                    aria-pressed={dateRange === key}
                    className={`monitor-range-btn${dateRange === key ? ' is-active' : ''}`}
                    onClick={() => {
                      setDateRange(key);
                      setPage(1);
                    }}
                  >
                    {t(`llmLogs.range${key === 'today' ? 'Today' : key === '7d' ? '7d' : '30d'}`)}
                  </button>
                ))}
              </div>
              <div className="monitor-controls-footer">
                <label
                  htmlFor="monitor-payload-logging"
                  aria-label={t('llmLogs.enableLogging')}
                  className={`monitor-payload-switch${settings.llm_log_enabled ? ' is-on' : ''}`}
                  title={t('llmLogs.enableLoggingHint')}
                >
                  <input
                    id="monitor-payload-logging"
                    type="checkbox"
                    checked={settings.llm_log_enabled}
                    disabled={isSavingToggle}
                    onChange={(event) => void handleToggleLogging(event.target.checked)}
                  />
                  <span className="monitor-payload-track" aria-hidden="true">
                    <span className="monitor-payload-thumb" />
                  </span>
                  <span className="monitor-payload-copy">
                    <span className="monitor-payload-title">{t('llmLogs.enableLogging')}</span>
                    <span className="monitor-payload-state">
                      {settings.llm_log_enabled ? t('llmLogs.savePayloadOn') : t('llmLogs.savePayloadOff')}
                    </span>
                  </span>
                </label>
                <Button
                  className="monitor-refresh-btn"
                  variant="secondary"
                  type="button"
                  disabled={isLoading}
                  onClick={() => { costCache.current.forEach((cached) => cached.controller.abort()); costCache.current.clear(); void loadData(); }}
                  icon={<RefreshCw size={14} />}
                >
                  {t('llmLogs.refresh')}
                </Button>
              </div>
            </article>

            <article className="monitor-metric-card is-requests">
              <div className="monitor-metric-head">
                <span className="monitor-metric-icon" aria-hidden="true"><Hash size={14} /></span>
                <span className="monitor-metric-label">{t('llmLogs.metricRequests')}</span>
              </div>
              <strong className="monitor-metric-value mono">{formatCompactNumber(summary.request_count, locale)}</strong>
              <span className="monitor-metric-sub">
                <span className="monitor-metric-sub-strong is-success">
                  {t('llmLogs.metricSuccess')} {formatCompactNumber(summary.success_count, locale)}
                </span>
                <span className="monitor-metric-dot" aria-hidden="true">·</span>
                <span className="monitor-metric-sub-strong is-error">
                  {t('llmLogs.metricErrors')} {formatCompactNumber(summary.error_count, locale)}
                </span>
              </span>
              <span className="monitor-metric-sub monitor-metric-rate">
                {t('llmLogs.metricSuccessRate')} {formatSuccessRate(summary.success_count, summary.request_count)}
              </span>
            </article>

            <article className="monitor-metric-card is-tokens">
              <div className="monitor-metric-head">
                <span className="monitor-metric-icon" aria-hidden="true"><Sparkles size={14} /></span>
                <span className="monitor-metric-label">{t('llmLogs.metricTotalTokens')}</span>
              </div>
              <strong className="monitor-metric-value mono">
                <TokenCompact
                  value={
                    summary.input_tokens
                    + summary.output_tokens
                    + summary.cache_read_tokens
                    + summary.cache_write_tokens
                  }
                />
              </strong>
              <span className="monitor-metric-sub">
                {t('ux.estimatedCost')} {costCoverage.unknown === costCoverage.sampled && costCoverage.unknown > 0 ? t('ux.priceUnknown') : formatCostValue(summary.cost_usd, t)}
              </span>
              <span className="monitor-metric-sub monitor-metric-rate">
                {t('ux.costCoverage', { count: costCoverage.sampled, total, unknown: costCoverage.unknown })}
              </span>
            </article>

            <article className="monitor-metric-card is-io">
              <div className="monitor-metric-head">
                <span className="monitor-metric-icon" aria-hidden="true"><ArrowDownToLine size={14} /></span>
                <span className="monitor-metric-label">{t('llmLogs.metricTokensIO')}</span>
              </div>
              <div className="monitor-metric-split">
                <div className="monitor-metric-split-item">
                  <span className="monitor-metric-split-label">
                    <ArrowDownToLine size={12} aria-hidden="true" />
                    {t('llmLogs.metricInputTokens')}
                  </span>
                  <strong className="monitor-metric-split-value mono">
                    <TokenCompact value={summary.input_tokens} />
                  </strong>
                  <span className="monitor-metric-share">
                    {formatSharePercent(
                      summary.input_tokens,
                      summary.input_tokens
                        + summary.output_tokens
                        + summary.cache_read_tokens
                        + summary.cache_write_tokens,
                      t,
                    )}
                  </span>
                </div>
                <div className="monitor-metric-split-item">
                  <span className="monitor-metric-split-label">
                    <ArrowUpFromLine size={12} aria-hidden="true" />
                    {t('llmLogs.metricOutputTokens')}
                  </span>
                  <strong className="monitor-metric-split-value mono">
                    <TokenCompact value={summary.output_tokens} />
                  </strong>
                  <span className="monitor-metric-share">
                    {formatSharePercent(
                      summary.output_tokens,
                      summary.input_tokens
                        + summary.output_tokens
                        + summary.cache_read_tokens
                        + summary.cache_write_tokens,
                      t,
                    )}
                  </span>
                </div>
              </div>
            </article>

            <article className="monitor-metric-card is-cache">
              <div className="monitor-metric-head">
                <span className="monitor-metric-icon" aria-hidden="true"><Database size={14} /></span>
                <span className="monitor-metric-label">{t('llmLogs.metricCacheIO')}</span>
              </div>
              <div className="monitor-metric-split">
                <div className="monitor-metric-split-item">
                  <span className="monitor-metric-split-label">
                    <ArrowDownToLine size={12} aria-hidden="true" />
                    {t('llmLogs.metricCacheReadTokens')}
                  </span>
                  <strong className="monitor-metric-split-value mono">
                    <TokenCompact value={summary.cache_read_tokens} />
                  </strong>
                  <span className="monitor-metric-share">
                    {formatSharePercent(
                      summary.cache_read_tokens,
                      summary.input_tokens
                        + summary.output_tokens
                        + summary.cache_read_tokens
                        + summary.cache_write_tokens,
                      t,
                    )}
                  </span>
                </div>
                <div className="monitor-metric-split-item">
                  <span className="monitor-metric-split-label">
                    <ArrowUpFromLine size={12} aria-hidden="true" />
                    {t('llmLogs.metricCacheWriteTokens')}
                  </span>
                  <strong className="monitor-metric-split-value mono">
                    <TokenCompact value={summary.cache_write_tokens} />
                  </strong>
                  <span className="monitor-metric-share">
                    {formatSharePercent(
                      summary.cache_write_tokens,
                      summary.input_tokens
                        + summary.output_tokens
                        + summary.cache_read_tokens
                        + summary.cache_write_tokens,
                      t,
                    )}
                  </span>
                </div>
              </div>
            </article>
          </div>
        </section>

        <div className="monitor-table-wrap form-card" aria-busy={isLoading}>
          {isLoading ? (
            <div className="monitor-empty" role="status" aria-live="polite">
              <p className="muted">{t('sidebar.loading')}</p>
            </div>
          ) : logs.length === 0 ? (
            <div className="monitor-empty">
              <ChartColumn size={28} className="empty-icon" />
              <p className="muted">{t('llmLogs.empty')}</p>
            </div>
          ) : (
            <table className="monitor-request-table">
              <thead>
                <tr>
                  <th>{t('llmLogs.time')}</th>
                  <th>{t('llmLogs.agent')}</th>
                  <th>{t('llmLogs.model')}</th>
                  <th>{t('llmLogs.status')}</th>
                  <th>{t('llmLogs.firstToken')}</th>
                  <th>{t('llmLogs.duration')}</th>
                  <th>{t('llmLogs.tokensIO')}</th>
                  <th>{t('llmLogs.cacheIO')}</th>
                  <th>{t('ux.estimatedCost')}</th>
                  <th>{t('llmLogs.logColumn')}</th>
                </tr>
              </thead>
              <tbody>
                {logs.map((log) => {
                  const agent = resolveAgent(log, agentById, agentByName);
                  const agentName = resolveAgentName(log, agentById, agentByName, t);
                  const cost = calculateCostUsd(log, providers);
                  const { date, time } = formatDateParts(log.created_at, locale);
                  const hasPayload = Boolean(log.has_payload);
                  const disabledHint = settings.llm_log_enabled
                    ? t('llmLogs.noPayloadHistoricHint')
                    : t('llmLogs.noPayloadHint');
                  return (
                    <tr key={log.id}>
                      <td data-field="time" data-label={t('llmLogs.time')}>
                        <span className="monitor-time-cell mono">
                          <span className="monitor-time-date">{date}</span>
                          <span className="monitor-time-clock">{time}</span>
                        </span>
                      </td>
                      <td data-field="agent" data-label={t('llmLogs.agent')}>
                        <span className="monitor-agent-cell">
                          <AvatarBadge
                            icon={agent?.avatar_icon ?? 'bot'}
                            color={agent?.avatar_color ?? '#64748b'}
                            size={14}
                            className="row-avatar monitor-agent-avatar"
                          />
                          <span>{agentName}</span>
                        </span>
                      </td>
                      <td data-field="model" data-label={t('llmLogs.model')}>
                        <span className="monitor-model-cell">
                          <span className="monitor-model-provider">{log.provider_name}</span>
                          <span className="monitor-model-id mono">{log.model_id}</span>
                        </span>
                      </td>
                      <td data-field="status" data-label={t('llmLogs.status')}>
                        <StatusBadge status={log.raw_status} unknownLabel={t('llmLogs.unknown')} />
                      </td>
                      <td data-field="firstToken" data-label={t('llmLogs.firstToken')}><LatencyBadge ms={log.first_token_ms} t={t} /></td>
                      <td data-field="duration" data-label={t('llmLogs.duration')}><LatencyBadge ms={log.duration_ms} t={t} /></td>
                      <td data-field="tokensIO" data-label={t('llmLogs.tokensIO')}>
                        {isFailedRequest(log.raw_status, log.error) ? (
                          <span className="monitor-empty-metric">{t('llmLogs.unknown')}</span>
                        ) : (
                          <SplitValue
                            left={formatTokenCount(log.input_tokens, t, locale)}
                            right={formatTokenCount(log.output_tokens, t, locale)}
                            leftMono
                            rightMono
                          />
                        )}
                      </td>
                      <td data-field="cacheIO" data-label={t('llmLogs.cacheIO')}>
                        {isFailedRequest(log.raw_status, log.error) ? (
                          <span className="monitor-empty-metric">{t('llmLogs.unknown')}</span>
                        ) : (
                          <SplitValue
                            left={formatTokenCount(log.cache_read_tokens, t, locale)}
                            right={formatTokenCount(log.cache_write_tokens, t, locale)}
                            leftMono
                            rightMono
                          />
                        )}
                      </td>
                      <td data-field="estimatedCost" data-label={t('ux.estimatedCost')}>
                        {isFailedRequest(log.raw_status, log.error) ? (
                          <span className="monitor-empty-metric">{t('llmLogs.unknown')}</span>
                        ) : (
                          <span className="monitor-cost-badge">{hasCostEstimate(log, providers) ? formatCostValue(cost, t) : t('ux.priceUnknown')}</span>
                        )}
                      </td>
                      <td className="monitor-actions">
                        <span
                          className={hasPayload ? 'monitor-log-action' : 'monitor-log-action is-disabled'}
                          title={hasPayload ? undefined : disabledHint}
                        >
                          <IconButton
                            variant="ghost"
                            onClick={() => void handleViewPayload(log.id, hasPayload)}
                            label={hasPayload ? t('llmLogs.viewLog') : t('llmLogs.noPayload')}
                            title={hasPayload ? t('llmLogs.viewLog') : disabledHint}
                            disabled={!hasPayload}
                            className={hasPayload ? undefined : 'is-disabled-log'}
                          >
                            <FileText size={14} />
                          </IconButton>
                        </span>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          )}
        </div>

        {total > 0 && <div className="monitor-pagination" aria-label={t('llmLogs.pagination')}>
          <span className="monitor-pagination-range">
            {t('llmLogs.pageRange', { start: rangeStart, end: rangeEnd, total })}
          </span>
          <div className="monitor-pagination-controls">
            <button
              type="button"
              className="monitor-page-nav"
              disabled={page <= 1 || isLoading}
              onClick={() => setPage((current) => Math.max(1, current - 1))}
              aria-label={t('llmLogs.prevPage')}
            >
              <ChevronLeft size={16} />
            </button>
            {pageItems.map((item, index) => (
              item === 'ellipsis' ? (
                <span key={`e-${index}`} className="monitor-page-ellipsis">...</span>
              ) : (
                <button
                  key={item}
                  type="button"
                  className={`monitor-page-btn${item === page ? ' is-active' : ''}`}
                  disabled={isLoading}
                  onClick={() => setPage(item)}
                >
                  {item}
                </button>
              )
            ))}
            <button
              type="button"
              className="monitor-page-nav"
              disabled={page >= totalPages || isLoading}
              onClick={() => setPage((current) => Math.min(totalPages, current + 1))}
              aria-label={t('llmLogs.nextPage')}
            >
              <ChevronRight size={16} />
            </button>
            <label className="monitor-page-size">
              <span>{t('llmLogs.pageSize')}</span>
              <span className="monitor-page-size-control">
                <select
                  value={pageSize}
                  disabled={isLoading}
                  onChange={(event) => {
                    setPageSize(Number(event.target.value) as PageSize);
                    setPage(1);
                  }}
                >
                  {PAGE_SIZE_OPTIONS.map((size) => (
                    <option key={size} value={size}>{size}</option>
                  ))}
                </select>
                <ChevronDown size={14} className="monitor-page-size-chevron" aria-hidden="true" />
              </span>
            </label>
          </div>
        </div>}
          </div>
        )}
      />

      {selectedLog ? (
        <Dialog
          open
          title={t('llmLogs.detailTitle')}
          description={`${resolveAgentName(selectedLog, agentById, agentByName, t)} · ${selectedLog.provider_name} · ${selectedLog.model_id} · ${selectedLog.id}`}
          closeLabel={t('llmLogs.close')}
          onClose={() => { ++detailRequestRef.current; setSelectedLog(null); setIsDetailLoading(false); }}
          size="xl"
          className="llm-logs-modal monitor-detail-modal"
          bodyClassName="llm-logs-modal-body monitor-detail-modal-body"
        >
          <div className="monitor-detail">
            <div className="monitor-detail-metrics" aria-label={t('llmLogs.metrics')}>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.time')}</span>
                <span className="monitor-detail-metric-value">
                  {new Date(selectedLog.created_at).toLocaleString(locale === 'zh' ? 'zh-CN' : 'en-US')}
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.status')}</span>
                <span className="monitor-detail-metric-value">
                  <StatusBadge status={selectedLog.raw_status} unknownLabel={t('llmLogs.unknown')} />
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.firstToken')}</span>
                <span className="monitor-detail-metric-value">
                  <LatencyBadge ms={selectedLog.first_token_ms} t={t} />
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.duration')}</span>
                <span className="monitor-detail-metric-value">
                  <LatencyBadge ms={selectedLog.duration_ms} t={t} />
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.inputTokens')}</span>
                <span className="monitor-detail-metric-value mono">
                  {formatTokenCount(selectedLog.input_tokens, t, locale)}
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.outputTokens')}</span>
                <span className="monitor-detail-metric-value mono">
                  {formatTokenCount(selectedLog.output_tokens, t, locale)}
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.cacheReadTokens')}</span>
                <span className="monitor-detail-metric-value mono">
                  {formatTokenCount(selectedLog.cache_read_tokens, t, locale)}
                </span>
              </div>
              <div className="monitor-detail-metric">
                <span className="monitor-detail-metric-label">{t('llmLogs.cacheWriteTokens')}</span>
                <span className="monitor-detail-metric-value mono">
                  {formatTokenCount(selectedLog.cache_write_tokens, t, locale)}
                </span>
              </div>
              <div className="monitor-detail-metric is-accent">
                <span className="monitor-detail-metric-label">{t('ux.estimatedCost')}</span>
                <span className="monitor-detail-metric-value">
                  <span className="monitor-cost-badge">
                    {hasCostEstimate(selectedLog, providers) ? formatCostValue(calculateCostUsd(selectedLog, providers), t) : t('ux.priceUnknown')}
                  </span>
                </span>
              </div>
            </div>

            {selectedLog.error ? (
              <div className="monitor-detail-error">
                <strong>{t('llmLogs.error')}</strong>
                <span>{selectedLog.error}</span>
              </div>
            ) : null}

            <div className="monitor-detail-panel">
              <div className="monitor-detail-toolbar">
                <Tabs idPrefix="monitor-detail" label={t('llmLogs.detailNavigation')} value={activeTab} onChange={setActiveTab} items={[
                  { key: 'request', label: t('llmLogs.request'), panelId: 'monitor-detail-content' },
                  { key: 'response', label: t('llmLogs.response'), panelId: 'monitor-detail-content' },
                ]} />
                <div className="monitor-detail-navigation" role="group" aria-label={t('llmLogs.detailNavigation')}>
                  <IconButton
                    variant="ghost"
                    type="button"
                    className="monitor-detail-nav-button"
                    onClick={() => handleNavigateDetail(-1)}
                    disabled={!canGoPrevious || isDetailLoading}
                    label={t('llmLogs.previousRequest')}
                  >
                    <ChevronLeft size={16} />
                  </IconButton>
                  <IconButton
                    variant="ghost"
                    type="button"
                    className="monitor-detail-nav-button"
                    onClick={() => handleNavigateDetail(1)}
                    disabled={!canGoNext || isDetailLoading}
                    label={t('llmLogs.nextRequest')}
                  >
                    <ChevronRight size={16} />
                  </IconButton>
                </div>
              </div>

              <div className="monitor-detail-content" id="monitor-detail-content" role="tabpanel" aria-labelledby={`monitor-detail-tab-${activeTab}`}>
                <IconButton
                  variant="ghost"
                  type="button"
                  className="monitor-detail-copy-button"
                  onClick={handleCopy}
                  disabled={isDetailLoading}
                  label={copied ? t('chat.copied') : t('chat.copy')}
                  title={copied ? t('chat.copied') : t('chat.copy')}
                >
                  <Copy size={15} />
                </IconButton>
                {activeTab === 'request' ? (
                  <pre className="llm-logs-content monitor-detail-code">
                    {formatRawJson(selectedLog.raw_request, truncationMarker)}
                  </pre>
                ) : (
                  <pre className="llm-logs-content monitor-detail-code">
                    {formattedResponse?.formatted || selectedLog.error || t('llmLogs.emptyPayload')}
                  </pre>
                )}
              </div>
            </div>
          </div>
        </Dialog>
      ) : null}
    </>
  );
}



