import '../../styles/features/scheduling.css';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import type { KeyboardEvent } from 'react';
import {
  AlertCircle,
  ArrowLeft,
  CalendarClock,
  CheckCircle2,
  Clock3,
  ExternalLink,
  History,
  Play,
  Plus,
  Save,
  Trash2,
  XCircle,
} from 'lucide-react';

import type {
  Agent,
  ChatChannel,
  ChatGroup,
  Conversation,
  ConversationHeartbeat,
  ConversationHeartbeatExecution,
  ModelProvider,
  ScheduledTask,
  ScheduledTaskExecution,
} from '../../types';
import {
  createScheduledTask,
  deleteHeartbeat,
  deleteScheduledTask,
  listChannels,
  listConversations,
  listGroups,
  listHeartbeats,
  listHeartbeatExecutions,
  listScheduledTaskExecutions,
  listScheduledTasks,
  runHeartbeat as runHeartbeatRequest,
  runScheduledTask,
  setHeartbeat,
  setHeartbeatEnabled,
  setScheduledTaskEnabled,
  updateScheduledTask,
} from '../../api';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { Button, EmptyState, FormField, IconButton, ListItem, PaneHeader, useFeedback, Tabs } from '../../components/ui';
import { useNow } from '../../hooks/useNow';
import { useSessionState } from '../../hooks/useSessionState';
import { useBeforeUnloadGuard } from '../../hooks/useBeforeUnloadGuard';
import { usePolling } from '../../hooks/usePolling';
import { mapConcurrent } from '../../utils/async';
import { ScheduleTimeFields, HeartbeatIntervalField } from './ScheduleTimeFields';
import { agentDisplayName } from '../../components/AgentListItem';
import { ExecutorOptions } from '../../components/ExecutorOptions';
import { executorValue, parseTaskExecutor } from '../../utils/executor';

interface SchedulingPanelProps {
  agents: Agent[];
  providers: ModelProvider[];
  onOpenMain: () => void;
  onBackToList: () => void;
  onOpenConversation: (scopeId: string, conversationId: string) => void;
}

type Mode = 'cron' | 'heartbeat';

// Keep the session draft key for existing agents. Group values use the group: prefix.
const EMPTY_CRON = { agentId: '', notifyChannelId: '', schedule: '0 9 * * *', prompt: '', timezone: '+08:00' };
const EMPTY_HEARTBEAT = { conversationId: '', interval: '10m', prompt: '' };
type CronForm = typeof EMPTY_CRON;
type HeartbeatForm = typeof EMPTY_HEARTBEAT;
type Translate = (path: string, params?: Record<string, string | number>) => string;

function cronDraft(task: ScheduledTask): CronForm {
  return {
    agentId: executorValue(task.agent_id, task.group_id),
    notifyChannelId: task.notify_channel_id ?? '',
    schedule: task.schedule_expr,
    prompt: task.prompt,
    timezone: task.timezone_offset,
  };
}

function groupName(groups: ChatGroup[], id: string, t: Translate) {
  return groups.find((group) => group.id === id)?.name ?? t('tasks.unavailableGroup');
}

export function SchedulingPanel({ agents, providers, onOpenMain, onBackToList, onOpenConversation }: SchedulingPanelProps) {
  const { t, locale } = useI18n();
  const { toast, confirm } = useFeedback();
  const [mode, setMode] = useSessionState<Mode>('schedule-mode', 'cron');
  const [tasks, setTasks] = useState<ScheduledTask[]>([]);
  const [channels, setChannels] = useState<ChatChannel[] | null>([]);
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [heartbeats, setHeartbeats] = useState<ConversationHeartbeat[]>([]);
  const [conversations, setConversations] = useState<Conversation[]>([]);
  const [executions, setExecutions] = useState<ScheduledTaskExecution[]>([]);
  const [heartbeatExecutions, setHeartbeatExecutions] = useState<ConversationHeartbeatExecution[]>([]);
  const [selectedId, setSelectedId] = useSessionState('schedule-selected', '');
  const [creating, setCreating] = useSessionState('schedule-creating', false);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [cronDraftForm, setCronForm] = useSessionState('schedule-cron-form', EMPTY_CRON);
  const [heartbeatForm, setHeartbeatForm] = useSessionState('schedule-heartbeat-form', EMPTY_HEARTBEAT);
  const [drafts, setDrafts] = useSessionState<Record<string, CronForm | HeartbeatForm>>('schedule-drafts', {});
  const [loadError, setLoadError] = useState('');
  const [historyError, setHistoryError] = useState('');
  const [historyLoading, setHistoryLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [showErrors, setShowErrors] = useState(false);
  const [pendingToggles, setPendingToggles] = useState<Set<string>>(new Set());
  const pendingTogglesRef = useRef(new Set<string>());
  const busyRef = useRef(false);
  const savingRef = useRef(false);
  const selectionRef = useRef({ mode, selectedId });
  selectionRef.current = { mode, selectedId };
  const refreshInFlightRef = useRef(false);
  const refreshRequestIdRef = useRef(0);
  const taskExecutionsRequestIdRef = useRef(0);
  const heartbeatExecutionsRequestIdRef = useRef(0);
  const invalidateTaskExecutions = useCallback(() => {
    ++taskExecutionsRequestIdRef.current;
  }, []);
  const invalidateHeartbeatExecutions = useCallback(() => {
    ++heartbeatExecutionsRequestIdRef.current;
  }, []);

  const selectedTask = mode === 'cron' ? tasks.find((task) => task.id === selectedId) : undefined;
  const selectedHeartbeat = mode === 'heartbeat'
    ? heartbeats.find((heartbeat) => heartbeat.conversation_id === selectedId)
    : undefined;
  const selectedHeartbeatAgent = selectedHeartbeat ? agents.find((agent) => agent.id === selectedHeartbeat.agent_id) : undefined;
  const selectedHeartbeatProvider = selectedHeartbeatAgent ? providers.find((provider) => provider.id === selectedHeartbeatAgent.model_provider_id) : undefined;
  const conversationById = useMemo(() => new Map(conversations.map((item) => [item.id, item])), [conversations]);
  const emptyMode = mode === 'cron' ? tasks.length === 0 : heartbeats.length === 0;
  const startSchedule = mode === 'cron' ? createCron : createHeartbeat;
  const modeTitle = mode === 'cron' ? t('scheduling.cronTitle') : t('scheduling.heartbeatTitle');
  const modeDetails = mode === 'cron' ? t('scheduling.cronDetails') : t('scheduling.heartbeatDetails');
  const activeItem = mode === 'cron' ? selectedTask : selectedHeartbeat;
  const newCron = { ...EMPTY_CRON, agentId: agents[0]?.id ?? '' };
  const newHeartbeat = { ...EMPTY_HEARTBEAT, conversationId: conversations[0]?.id ?? '' };
  const originalCron = creating ? newCron : selectedTask && cronDraft(selectedTask);
  // Drafts saved before notification channels were added have no channel field.
  const cronForm = { ...cronDraftForm, notifyChannelId: cronDraftForm.notifyChannelId ?? originalCron?.notifyChannelId ?? '' };
  const originalHeartbeat = creating ? newHeartbeat : selectedHeartbeat && {
    conversationId: selectedHeartbeat.conversation_id,
    interval: formatInterval(selectedHeartbeat.interval_seconds),
    prompt: selectedHeartbeat.prompt,
  };
  const cronDirty = Boolean(originalCron && (
    cronForm.notifyChannelId !== originalCron.notifyChannelId
    || cronForm.agentId !== originalCron.agentId || cronForm.schedule !== originalCron.schedule
    || cronForm.prompt !== originalCron.prompt || cronForm.timezone !== originalCron.timezone
  ));
  const heartbeatDirty = Boolean(originalHeartbeat && (
    heartbeatForm.conversationId !== originalHeartbeat.conversationId
    || heartbeatForm.interval !== originalHeartbeat.interval || heartbeatForm.prompt !== originalHeartbeat.prompt
  ));
  const isDirty = mode === 'cron' ? cronDirty : heartbeatDirty;
  useBeforeUnloadGuard(isDirty);
  const headerActions = (creating || activeItem) ? (
    <EditorActions
      saving={saving || busy}
      t={t}
      dirty={isDirty}
      creating={creating}
      onSave={mode === 'cron' ? () => void saveCron() : () => void saveHeartbeat()}
      onRun={!creating && activeItem ? () => void runCurrent() : undefined}
      onRemove={!creating && selectedId ? () => void removeCurrent() : undefined}
    />
  ) : undefined;

  const refresh = useCallback(async (options?: { silent?: boolean }) => {
    if (options?.silent && refreshInFlightRef.current) return;
    refreshInFlightRef.current = true;
    const requestId = ++refreshRequestIdRef.current;
    if (!options?.silent) setLoading(true);
    try {
      const [nextTasks, nextHeartbeats, conversationGroups, nextGroups, nextChannels] = await Promise.all([
        listScheduledTasks(),
        listHeartbeats(),
        selectionRef.current.mode === 'heartbeat' ? mapConcurrent(agents, 4, (agent) => listConversations(agent.id)) : Promise.resolve(null),
        listGroups().catch(() => null),
        listChannels().catch(() => null),
      ]);
      if (requestId !== refreshRequestIdRef.current) return;
      setTasks(nextTasks);
      if (nextGroups) setGroups(nextGroups);
      setChannels(nextChannels);
      setHeartbeats(nextHeartbeats);
      if (conversationGroups) setConversations(conversationGroups.flat());
      setLoadError('');
      const { mode, selectedId } = selectionRef.current;
      if (mode === 'cron' && selectedId && !nextTasks.some((task) => task.id === selectedId)) setSelectedId('');
      if (mode === 'heartbeat' && selectedId && !nextHeartbeats.some((item) => item.conversation_id === selectedId)) setSelectedId('');
    } catch (error) {
      if (requestId !== refreshRequestIdRef.current) return;
      setLoadError(error instanceof Error ? error.message : t('scheduling.loadFailed'));
    } finally {
      if (requestId === refreshRequestIdRef.current) { refreshInFlightRef.current = false; if (!options?.silent) setLoading(false); }
    }
  }, [agents, t, setSelectedId]);

  useEffect(() => { void refresh(); }, [refresh]);

  usePolling(() => refresh({ silent: true }), 30_000, true, false);
  useEffect(() => { if (mode === 'heartbeat') void refresh({ silent: true }); }, [mode, refresh]);
  useEffect(() => () => { ++refreshRequestIdRef.current; }, []);

  const selectedTaskId = selectedTask?.id;
  const refreshExecutions = useCallback(async (taskId: string) => {
    const requestId = ++taskExecutionsRequestIdRef.current;
    try {
      const next = await listScheduledTaskExecutions(taskId);
      if (requestId === taskExecutionsRequestIdRef.current) { setExecutions(next); setHistoryError(''); }
    } catch {
      if (requestId === taskExecutionsRequestIdRef.current) setHistoryError(t('scheduling.loadFailed'));
    } finally { if (requestId === taskExecutionsRequestIdRef.current) setHistoryLoading(false); }
  }, [t]);

  useEffect(() => {
    if (!selectedTaskId) {
      invalidateTaskExecutions();
      setExecutions([]);
      return;
    }
    void refreshExecutions(selectedTaskId);
    setHistoryLoading(true);
    setExecutions([]);

    return () => {
      invalidateTaskExecutions();
    };
  }, [invalidateTaskExecutions, refreshExecutions, selectedTaskId]);

  const selectedHeartbeatId = selectedHeartbeat?.conversation_id;
  const refreshHeartbeatExecutions = useCallback(async (conversationId: string) => {
    const requestId = ++heartbeatExecutionsRequestIdRef.current;
    try {
      const next = await listHeartbeatExecutions(conversationId);
      if (requestId === heartbeatExecutionsRequestIdRef.current) { setHeartbeatExecutions(next); setHistoryError(''); }
    } catch {
      if (requestId === heartbeatExecutionsRequestIdRef.current) setHistoryError(t('scheduling.loadFailed'));
    } finally { if (requestId === heartbeatExecutionsRequestIdRef.current) setHistoryLoading(false); }
  }, [t]);

  useEffect(() => {
    if (!selectedHeartbeatId) {
      invalidateHeartbeatExecutions();
      setHeartbeatExecutions([]);
      return;
    }
    void refreshHeartbeatExecutions(selectedHeartbeatId);
    setHistoryLoading(true);
    setHeartbeatExecutions([]);

    return () => {
      invalidateHeartbeatExecutions();
    };
  }, [invalidateHeartbeatExecutions, refreshHeartbeatExecutions, selectedHeartbeatId]);

  usePolling(() => selectedTaskId ? refreshExecutions(selectedTaskId) : Promise.resolve(), 3000, Boolean(selectedTaskId), false);
  usePolling(() => selectedHeartbeatId ? refreshHeartbeatExecutions(selectedHeartbeatId) : Promise.resolve(), 3000, Boolean(selectedHeartbeatId), false);

  function rememberDraft() {
    const key = `${mode}:${creating ? 'new' : selectedId}`;
    if (!isDirty && (!drafts[key] || (!creating && !activeItem))) return;
    setDrafts((current) => {
      const next = { ...current };
      if (isDirty) next[key] = mode === 'cron' ? cronForm : heartbeatForm;
      else delete next[key];
      return next;
    });
  }

  function selectMode(nextMode: Mode) {
    if (savingRef.current || busyRef.current) return;
    rememberDraft();
    setHistoryError('');
    setShowErrors(false);
    setMode(nextMode);
    setCreating(false);
    setSelectedId('');
    onOpenMain();
  }

  function selectTask(task: ScheduledTask) {
    if (savingRef.current || busyRef.current) return;
    if (mode === 'cron' && selectedId === task.id && !creating) { onOpenMain(); return; }
    rememberDraft();
    setHistoryError('');
    setShowErrors(false);
    setMode('cron');
    setCreating(false);
    setSelectedId(task.id);
    setCronForm((drafts[`cron:${task.id}`] as CronForm | undefined) ?? cronDraft(task));
    onOpenMain();
  }

  function selectHeartbeat(heartbeat: ConversationHeartbeat) {
    if (savingRef.current || busyRef.current) return;
    if (mode === 'heartbeat' && selectedId === heartbeat.conversation_id && !creating) { onOpenMain(); return; }
    rememberDraft();
    setHistoryError('');
    setShowErrors(false);
    setMode('heartbeat');
    setCreating(false);
    setSelectedId(heartbeat.conversation_id);
    setHeartbeatForm((drafts[`heartbeat:${heartbeat.conversation_id}`] as HeartbeatForm | undefined) ?? { conversationId: heartbeat.conversation_id, interval: formatInterval(heartbeat.interval_seconds), prompt: heartbeat.prompt });
    onOpenMain();
  }

  function createCron() {
    if (savingRef.current || busyRef.current) return;
    if (mode === 'cron' && creating) { onOpenMain(); return; }
    rememberDraft();
    setHistoryError('');
    setShowErrors(false);
    setMode('cron');
    setSelectedId('');
    setCreating(true);
    setCronForm((drafts['cron:new'] as CronForm | undefined) ?? newCron);
    onOpenMain();
  }

  function createHeartbeat() {
    if (savingRef.current || busyRef.current) return;
    if (mode === 'heartbeat' && creating) { onOpenMain(); return; }
    rememberDraft();
    setHistoryError('');
    setShowErrors(false);
    setMode('heartbeat');
    setSelectedId('');
    setCreating(true);
    setHeartbeatForm((drafts['heartbeat:new'] as HeartbeatForm | undefined) ?? newHeartbeat);
    onOpenMain();
  }

  async function saveCron() {
    if (savingRef.current) return undefined;
    const executor = parseTaskExecutor(cronForm.agentId);
    if (!executor || !cronForm.schedule.trim() || !cronForm.prompt.trim()) {
      setShowErrors(true);
      document.getElementById(!executor ? 'scheduling-agent' : !cronForm.schedule.trim() ? 'scheduling-schedule' : 'scheduling-prompt')?.focus();
      toast.warning(t('scheduling.invalidForm'));
      return undefined;
    }
    savingRef.current = true;
    setSaving(true);
    try {
      const payload = {
        ...(executor.kind === 'group' ? { group_id: executor.id } : { agent_id: executor.id }),
        ...(cronForm.notifyChannelId !== originalCron?.notifyChannelId
          ? { notify_channel_id: cronForm.notifyChannelId || null } : {}),
        schedule: cronForm.schedule, prompt: cronForm.prompt, timezone_offset: cronForm.timezone,
      };
      const saved = selectedTask && !creating
        ? await updateScheduledTask(selectedTask.id, payload)
        : await createScheduledTask(payload);
      setTasks((current) => current.some((item) => item.id === saved.id) ? current.map((item) => item.id === saved.id ? saved : item) : [saved, ...current]);
      setCreating(false);
      setSelectedId(saved.id);
      setCronForm(cronDraft(saved));
      clearSavedDraft('cron', saved.id);
      return saved;
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('scheduling.saveFailed'));
      return undefined;
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  async function saveHeartbeat() {
    if (savingRef.current) return undefined;
    if (!heartbeatForm.conversationId || !heartbeatForm.interval.trim() || !heartbeatForm.prompt.trim()) {
      setShowErrors(true);
      document.getElementById(!heartbeatForm.conversationId ? 'scheduling-conversation' : !heartbeatForm.interval.trim() ? 'scheduling-interval' : 'scheduling-heartbeat-prompt')?.focus();
      toast.warning(t('scheduling.invalidForm'));
      return undefined;
    }
    const seconds = parseInterval(heartbeatForm.interval);
    if (!seconds) {
      document.getElementById('scheduling-interval')?.focus();
      toast.warning(t('scheduling.intervalHint'));
      return undefined;
    }
    savingRef.current = true;
    setSaving(true);
    try {
      const previousConversationId = selectedHeartbeat?.conversation_id;
      const saved = await setHeartbeat(previousConversationId ?? heartbeatForm.conversationId, {
        conversation_id: heartbeatForm.conversationId,
        interval_seconds: seconds,
        prompt: heartbeatForm.prompt,
      });
      setHeartbeats((current) => {
        const withoutPrevious = previousConversationId && previousConversationId !== saved.conversation_id
          ? current.filter((item) => item.conversation_id !== previousConversationId)
          : current;
        return withoutPrevious.some((item) => item.conversation_id === saved.conversation_id)
          ? withoutPrevious.map((item) => item.conversation_id === saved.conversation_id ? saved : item)
          : [saved, ...withoutPrevious];
      });
      setCreating(false);
      setSelectedId(saved.conversation_id);
      setHeartbeatForm({ conversationId: saved.conversation_id, interval: formatInterval(saved.interval_seconds), prompt: saved.prompt });
      clearSavedDraft('heartbeat', saved.conversation_id);
      return saved;
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('scheduling.saveFailed'));
      return undefined;
    } finally {
      savingRef.current = false;
      setSaving(false);
    }
  }

  async function withPendingToggle(id: string, operation: () => Promise<void>) {
    if (pendingTogglesRef.current.has(id) || savingRef.current || busyRef.current) return;
    pendingTogglesRef.current.add(id);
    setPendingToggles(new Set(pendingTogglesRef.current));
    try { await operation(); }
    catch (error) { toast.error(error instanceof Error ? error.message : t('scheduling.saveFailed')); }
    finally { pendingTogglesRef.current.delete(id); setPendingToggles(new Set(pendingTogglesRef.current)); }
  }
  function toggleCron(task: ScheduledTask) {
    return withPendingToggle(task.id, async () => {
      const updated = await setScheduledTaskEnabled(task.id, !task.enabled);
      setTasks((current) => current.map((item) => item.id === updated.id ? updated : item));
    });
  }
  function toggleHeartbeat(item: ConversationHeartbeat) {
    return withPendingToggle(item.conversation_id, async () => {
      const updated = await setHeartbeatEnabled(item.conversation_id, !item.enabled);
      setHeartbeats((current) => current.map((heartbeat) => heartbeat.conversation_id === updated.conversation_id ? updated : heartbeat));
    });
  }

  async function discardCurrentDraft() {
    if (!await confirm({ title: t('ux.discardDraft'), message: t('ux.discardDraftHint'), confirmLabel: t('ux.discardDraft'), tone: 'warning' })) return;
    setDrafts((current) => { const next = { ...current }; delete next[`${mode}:${creating ? 'new' : selectedId}`]; return next; });
    if (creating) { setCreating(false); setSelectedId(''); }
    else if (selectedTask) setCronForm(cronDraft(selectedTask));
    else if (selectedHeartbeat) setHeartbeatForm({ conversationId: selectedHeartbeat.conversation_id, interval: formatInterval(selectedHeartbeat.interval_seconds), prompt: selectedHeartbeat.prompt });
  }

  function clearSavedDraft(kind: Mode, id: string) {
    setDrafts((current) => {
      const next = { ...current };
      delete next[`${kind}:${id}`];
      if (creating) delete next[`${kind}:new`];
      return next;
    });
  }

  async function runCurrent() {
    if (busyRef.current || savingRef.current || pendingTogglesRef.current.has(selectedId)) return;
    busyRef.current = true;
    setBusy(true);
    try {
      if (mode === 'cron') {
        const task = isDirty ? await saveCron() : selectedTask;
        if (!task) return;
        const updated = await runScheduledTask(task.id);
        setTasks((current) => current.map((item) => item.id === updated.id ? updated : item));
        void refreshExecutions(task.id);
      } else {
        const heartbeat = isDirty ? await saveHeartbeat() : selectedHeartbeat;
        if (!heartbeat) return;
        const updated = await runHeartbeatRequest(heartbeat.conversation_id);
        setHeartbeats((current) => current.map((item) => item.conversation_id === updated.conversation_id ? updated : item));
        void refreshHeartbeatExecutions(heartbeat.conversation_id);
      }
      toast.success(t('ux.runStarted'));
    } catch (error) { toast.error(error instanceof Error ? error.message : t('scheduling.saveFailed')); }
    finally { busyRef.current = false; setBusy(false); }
  }

  async function removeCurrent() {
    if (!selectedId || busyRef.current || savingRef.current) return;
    if (!await confirm({ title: t('scheduling.remove'), message: t('scheduling.deleteConfirm'), confirmLabel: t('common.delete'), tone: 'danger' })) return;
    busyRef.current = true; setBusy(true);
    try {
      if (mode === 'cron') {
        await deleteScheduledTask(selectedId);
        setTasks((current) => current.filter((item) => item.id !== selectedId));
      } else {
        await deleteHeartbeat(selectedId);
        setHeartbeats((current) => current.filter((item) => item.conversation_id !== selectedId));
      }
      setSelectedId('');
      setCreating(false);
    } catch (error) { toast.error(error instanceof Error ? error.message : t('scheduling.saveFailed')); }
    finally { busyRef.current = false; setBusy(false); }
  }

  return (
    <PanelShell
      className="scheduling-panel"
      sidebar={(
        <section className="context-pane scheduling-list-pane" aria-label={t('scheduling.title')}>
          <PaneHeader
            title={t('scheduling.title')}
            actions={<IconButton variant="ghost" type="button" label={mode === 'cron' ? t('scheduling.newCron') : t('scheduling.newHeartbeat')} onClick={startSchedule}><Plus size={18} /></IconButton>}
          />
          <Tabs idPrefix="scheduling-list" className="scheduling-list-tabs" label={t('scheduling.title')} value={mode} onChange={selectMode} items={[
            { key: 'cron', panelId: 'scheduling-list-content', label: t('scheduling.cron'), icon: <CalendarClock size={16} />, count: tasks.length },
            { key: 'heartbeat', panelId: 'scheduling-list-content', label: t('scheduling.heartbeat'), icon: <Clock3 size={16} />, count: heartbeats.length },
          ]} />
          <div className="scheduling-items" id="scheduling-list-content" role="tabpanel" aria-labelledby={`scheduling-list-tab-${mode}`}>
            {loading ? <p role="status">{t('sidebar.loading')}</p> : null}
            {loadError ? <div className="page-recovery" role="alert"><span>{loadError}</span><Button onClick={() => void refresh()}>{t('common.retry')}</Button></div> : null}
            {mode === 'cron' && tasks.map((task) => (
              <ListItem
                key={task.id}
                active={task.id === selectedId && !creating}
                onClick={() => selectTask(task)}
                title={task.prompt}
                subtitle={`${task.schedule_expr} · ${task.group_id ? groupName(groups, task.group_id, t) : agentName(agents, task.agent_id, t)}`}
                trailing={<SchedulingListControl disabled={pendingToggles.has(task.id) || saving || busy} enabled={task.enabled} label={task.prompt} nextRunAt={task.next_run_at} onToggle={() => void toggleCron(task)} onRefresh={() => void refresh({ silent: true })} t={t} />}
              />
            ))}
            {mode === 'heartbeat' && heartbeats.map((item) => (
              <ListItem
                key={item.conversation_id}
                active={item.conversation_id === selectedId && !creating}
                onClick={() => selectHeartbeat(item)}
                title={conversationById.get(item.conversation_id)?.title ?? item.conversation_id}
                subtitle={`${formatInterval(item.interval_seconds)} · ${item.prompt}`}
                trailing={<SchedulingListControl disabled={pendingToggles.has(item.conversation_id) || saving || busy} enabled={item.enabled} label={conversationById.get(item.conversation_id)?.title ?? item.conversation_id} nextRunAt={item.next_fire_at} onToggle={() => void toggleHeartbeat(item)} onRefresh={() => void refresh({ silent: true })} t={t} />}
              />
            ))}
            {emptyMode && !loading && !loadError && (
              <div className="schedule-list-empty">
                <p>{mode === 'cron' ? t('scheduling.noCron') : t('scheduling.noHeartbeat')}</p>
                <Button onClick={startSchedule} icon={<Plus size={16} />}>
                  {mode === 'cron' ? t('workspace.newSchedule') : t('workspace.newHeartbeat')}
                </Button>
              </div>
            )}
          </div>
        </section>
      )}
      main={(
        <div className="main-pane config-main scheduling-main">
          <PaneHeader
            variant="page"
            leading={<Button className="main-back-button" variant="ghost" type="button" onClick={onBackToList} icon={<ArrowLeft size={17} />}>{t('common.back')}</Button>}

            title={creating ? (mode === 'cron' ? t('scheduling.newCron') : t('scheduling.newHeartbeat')) : modeTitle}
            description={modeDetails}
            actions={creating ? undefined : headerActions}
          />
          <fieldset className="editor-fieldset" disabled={saving || busy}>
          {!creating && !selectedId && !loading && !loadError && (
            <div className="schedule-start">
              <EmptyState
                icon={mode === 'cron' ? <CalendarClock size={28} /> : <Clock3 size={28} />}
                title={emptyMode
                  ? t(mode === 'cron' ? 'scheduling.noCron' : 'scheduling.noHeartbeat')
                  : t(mode === 'cron' ? 'scheduling.selectCron' : 'scheduling.selectHeartbeat')}
                description={t(mode === 'cron' ? 'workspace.scheduleHint' : 'workspace.followHint')}
                action={<Button variant="primary" onClick={startSchedule} icon={<Plus size={16} />}>
                  {t(mode === 'cron' ? 'workspace.newSchedule' : 'workspace.newHeartbeat')}
                </Button>}
              />
            </div>
          )}
          {(creating || (mode === 'cron' && selectedTask)) && mode === 'cron' ? <CronEditor key={selectedId} showErrors={showErrors} form={cronForm} agents={agents} groups={groups} channels={channels} t={t} onChange={setCronForm} /> : null}
          {(creating || (mode === 'heartbeat' && selectedHeartbeat)) && mode === 'heartbeat' ? <HeartbeatEditor showErrors={showErrors} agents={agents} form={heartbeatForm} conversations={conversations} t={t} onChange={setHeartbeatForm} /> : null}
          </fieldset>
          {(creating || isDirty) && (
            <div className="schedule-save-bar">
              {isDirty && <span role="status">{t('ux.unsavedDraft')}</span>}
              {isDirty && <Button disabled={saving || busy} variant="ghost" onClick={() => void discardCurrentDraft()}>{t('ux.discardDraft')}</Button>}
              {creating && headerActions}
            </div>
          )}
          {historyError ? <div className="page-recovery" role="alert"><span>{historyError}</span><Button onClick={() => { if (selectedTaskId) void refreshExecutions(selectedTaskId); if (selectedHeartbeatId) void refreshHeartbeatExecutions(selectedHeartbeatId); }}>{t('common.retry')}</Button></div> : null}
          {historyLoading && selectedId ? <p role="status">{t('sidebar.loading')}</p> : null}
          {mode === 'cron' && selectedTask && !creating && !historyLoading && (!historyError || executions.length > 0) ? <ExecutionHistory executions={executions} locale={locale} t={t} task={selectedTask} agents={agents} groups={groups} providers={providers} onOpenConversation={onOpenConversation} /> : null}
          {mode === 'heartbeat' && selectedHeartbeat && !creating && !historyLoading && (!historyError || heartbeatExecutions.length > 0) ? <HeartbeatExecutionHistory executions={heartbeatExecutions} locale={locale} t={t} heartbeat={selectedHeartbeat} agent={selectedHeartbeatAgent} provider={selectedHeartbeatProvider} onOpenConversation={onOpenConversation} /> : null}
        </div>
      )}
    />
  );
}

function SchedulingToggle({ enabled, label, onToggle, t, disabled = false }: { enabled: boolean; disabled?: boolean; label: string; onToggle: () => void; t: Translate }) {
  function handleKeyDown(event: KeyboardEvent<HTMLSpanElement>) {
    if (disabled) return;
    if (event.key !== 'Enter' && event.key !== ' ') return;
    event.preventDefault();
    event.stopPropagation();
    onToggle();
  }

  return (
    <span
      className="toggle-switch scheduling-toggle-switch"
      role="switch"
      aria-disabled={disabled || undefined}
      aria-checked={enabled}
      aria-label={`${label} ${enabled ? t('scheduling.enabled') : t('scheduling.paused')}`}
      tabIndex={disabled ? -1 : 0}
      onClick={(event) => { event.stopPropagation(); if (!disabled) onToggle(); }}
      onKeyDown={handleKeyDown}
    >
      <span className="toggle-slider" />
    </span>
  );
}

function SchedulingListControl({
  enabled,
  disabled,
  label,
  nextRunAt,
  onToggle,
  onRefresh,
  t,
}: {
  enabled: boolean;
  disabled?: boolean;
  label: string;
  nextRunAt: string | null | undefined;
  onToggle: () => void;
  onRefresh: () => void;
  t: Translate;
}) {
  const now = useNow(enabled && Boolean(nextRunAt));
  const remainingMs = remainingUntil(nextRunAt, now);
  const expirationNotifiedRef = useRef(false);
  const onRefreshRef = useRef(onRefresh);
  onRefreshRef.current = onRefresh;
  useEffect(() => { expirationNotifiedRef.current = false; }, [enabled, nextRunAt]);
  useEffect(() => {
    if (enabled && remainingMs != null && remainingMs <= 0 && !expirationNotifiedRef.current) {
      expirationNotifiedRef.current = true;
      onRefreshRef.current();
    }
  }, [enabled, remainingMs]);

  return <div className="scheduling-list-control">
    <SchedulingToggle disabled={disabled} enabled={enabled} label={label} onToggle={onToggle} t={t} />
    <span className={`scheduling-list-status ${enabled ? 'is-running' : 'is-paused'}`} title={enabled ? formatCountdown(remainingMs) : t('scheduling.paused')}>
      {enabled ? formatCountdown(remainingMs) : t('scheduling.paused')}
    </span>
  </div>;
}

function CronEditor({
  form,
  showErrors,
  agents,
  groups,
  channels,
  t,
  onChange,
}: {
  form: CronForm;
  showErrors: boolean;
  agents: Agent[];
  groups: ChatGroup[];
  channels: ChatChannel[] | null;
  t: Translate;
  onChange: (form: CronForm) => void;
}) {
  const selectedChannel = channels?.find((channel) => channel.id === form.notifyChannelId);
  const channelHint = !channels ? t('channels.loadFailed')
    : !channels.length ? t('scheduling.noChannels')
    : selectedChannel?.connected && !selectedChannel.last_received_at ? t('scheduling.firstMessage') : undefined;
  return <div className="scheduling-editor entity-form">
    <section className="settings-card">
      <div className="card-header">
        <div className="settings-section-title">
          <h3>{t('scheduling.configuration')}</h3>
          <p>{t('scheduling.configurationHint')}</p>
        </div>
      </div>
      <div className="card-body scheduling-card-body">
        <div className="form-grid two-column scheduling-fields-grid">
          <FormField label={t('tasks.detail.executor')} htmlFor="scheduling-agent" required error={showErrors && !form.agentId ? t('ux.requiredField') : undefined}>
            <select id="scheduling-agent" value={form.agentId} onChange={(event) => onChange({ ...form, agentId: event.target.value })}>
              <option value="">{t('tasks.detail.executorNone')}</option>
              <ExecutorOptions agents={agents} groups={groups} value={form.agentId} />
            </select>
          </FormField>
          <FormField label={t('scheduling.notifyChannel')} htmlFor="scheduling-channel" hint={channelHint}>
            <select
              id="scheduling-channel"
              value={form.notifyChannelId}
              onChange={(event) => onChange({ ...form, notifyChannelId: event.target.value })}
            >
              <option value="">{t('scheduling.notifyOff')}</option>
              {form.notifyChannelId && !selectedChannel && (
                <option value={form.notifyChannelId} disabled>{t('scheduling.unavailableChannel')}</option>
              )}
              {channels?.map((channel) => {
                const available = channel.enabled && channel.connected && channel.binding_valid;
                return (
                  <option key={channel.id} value={channel.id} disabled={!available}>
                    {available ? channel.name : `${channel.name} · ${t(`channels.states.${channel.status}`)}`}
                  </option>
                );
              })}
            </select>
          </FormField>
          <ScheduleTimeFields schedule={form.schedule} timezone={form.timezone} onChange={(patch) => onChange({ ...form, ...patch })} />
        </div>
        <FormField required error={showErrors && !form.prompt.trim() ? t('ux.requiredField') : undefined} label={t('scheduling.prompt')} htmlFor="scheduling-prompt" hint={t('scheduling.promptHint')}>
          <textarea id="scheduling-prompt" value={form.prompt} onChange={(event) => onChange({ ...form, prompt: event.target.value })} rows={7} />
        </FormField>
      </div>
    </section>
  </div>;
}

function HeartbeatEditor({
  form,
  showErrors,
  agents,
  conversations,
  t,
  onChange,
}: {
  form: HeartbeatForm;
  showErrors: boolean;
  agents: Agent[];
  conversations: Conversation[];
  t: Translate;
  onChange: (form: HeartbeatForm) => void;
}) {
  const conversationsByAgent = useMemo(() => {
    const grouped = new Map<string, Conversation[]>();
    for (const conversation of conversations) {
      const group = grouped.get(conversation.agent_id);
      if (group) group.push(conversation); else grouped.set(conversation.agent_id, [conversation]);
    }
    return [...grouped.entries()];
  }, [conversations]);
  return <div className="scheduling-editor entity-form">
    <section className="settings-card">
      <div className="card-header">
        <div className="settings-section-title">
          <h3>{t('scheduling.configuration')}</h3>
          <p>{t('scheduling.heartbeatConfigurationHint')}</p>
        </div>
      </div>
      <div className="card-body scheduling-card-body">
        <div className="form-grid two-column scheduling-fields-grid">
          <FormField className="scheduling-conversation" label={t('scheduling.conversation')} htmlFor="scheduling-conversation" hint={conversations.length === 0 ? t('scheduling.noConversations') : t('scheduling.conversationHint')}>
            <select id="scheduling-conversation" value={form.conversationId} onChange={(event) => onChange({ ...form, conversationId: event.target.value })}>
              <option value="">{t('scheduling.conversation')}</option>
              {conversationsByAgent.map(([agentId, items]) => <optgroup key={agentId} label={agentName(agents, agentId, t)}>{items.map((conversation) => <option key={conversation.id} value={conversation.id}>{conversation.title}</option>)}</optgroup>)}
            </select>
          </FormField>
          <HeartbeatIntervalField value={form.interval} onChange={(interval) => onChange({ ...form, interval })} />
        </div>
        <FormField required error={showErrors && !form.prompt.trim() ? t('ux.requiredField') : undefined} label={t('scheduling.prompt')} htmlFor="scheduling-heartbeat-prompt" hint={t('scheduling.promptHint')}>
          <textarea id="scheduling-heartbeat-prompt" value={form.prompt} onChange={(event) => onChange({ ...form, prompt: event.target.value })} rows={7} />
        </FormField>
      </div>
    </section>
  </div>;
}

function EditorActions({ saving, t, dirty, creating, onSave, onRun, onRemove }: {
  saving: boolean;
  t: Translate;
  dirty: boolean;
  creating: boolean;
  onSave: () => void;
  onRun?: () => void;
  onRemove?: () => void;
}) {
  return <div className="scheduling-header-actions">
    {onRun ? <Button variant="primary" type="button" disabled={saving} onClick={onRun} icon={<Play size={17} />}>{t(dirty ? 'ux.saveAndRun' : 'scheduling.runNow')}</Button> : null}
    {onRemove ? <IconButton disabled={saving} variant="danger" type="button" label={t('scheduling.remove')} onClick={onRemove}><Trash2 size={17} /></IconButton> : null}
    {dirty || creating ? <Button variant={creating ? 'primary' : 'secondary'} type="button" disabled={saving} onClick={onSave} icon={<Save size={17} />}>{t(saving ? 'common.saving' : 'scheduling.saveChanges')}</Button> : null}
  </div>;
}

function ExecutionHistory({
  executions,
  locale,
  t,
  task,
  agents,
  groups,
  providers,
  onOpenConversation,
}: {
  executions: ScheduledTaskExecution[];
  locale: string;
  t: Translate;
  task: ScheduledTask;
  agents: Agent[];
  groups: ChatGroup[];
  providers: ModelProvider[];
  onOpenConversation: (scopeId: string, conversationId: string) => void;
}) {
  return <section className="settings-card scheduling-history">
    <div className="card-header">
      <div className="settings-section-title"><h3><History size={16} />{t('scheduling.executions')}</h3></div>
    </div>
    <div className="card-body scheduling-history-body">
      {executions.length === 0 ? <p className="scheduling-muted">{t('scheduling.noExecutions')}</p> : <div className="scheduling-history-list">{executions.map((execution) => {
        const status = executionStatus(execution.status, t);
        const agentId = execution.agent_id ?? task.agent_id;
        const agent = agents.find((item) => item.id === agentId);
        const provider = providers.find((item) => item.id === agent?.model_provider_id);
        const name = execution.group_id ? groupName(groups, execution.group_id, t) : execution.agent_name ?? agentName(agents, agentId, t);
        return <article key={execution.id} className={`scheduling-history-row is-${status.kind}`}>
          <div className="scheduling-history-row-header">
            <div className="scheduling-history-meta">
              <span>{t('tasks.detail.executor')}: {name}</span>
              <span>{t('scheduling.model')}: {execution.provider_name ?? provider?.name ?? agent?.model_provider_id ?? '—'} / {execution.model_id ?? agent?.model_id ?? '—'}</span>
              {execution.started_at ? <span>{t('scheduling.startedAt')}: {formatDate(execution.started_at, locale)}</span> : null}
              {execution.finished_at ? <span>{t('scheduling.finishedAt')}: {formatDate(execution.finished_at, locale)}</span> : null}
              {execution.started_at && execution.finished_at ? <span><Clock3 size={14} />{t('scheduling.duration')}: {formatDuration(execution.started_at, execution.finished_at, t)}</span> : null}
            </div>
            <div className="scheduling-history-status">
              {execution.trigger_type === 'manual' ? <span className="scheduling-trigger-badge">{t('scheduling.manualExecution')}</span> : null}
              <span className={`scheduling-status-badge is-${status.kind}`}><status.icon size={14} />{status.label}</span>
            </div>
          </div>
          <div className="scheduling-history-result">
            {execution.output_preview ? <p className="scheduling-output-preview" title={execution.output_preview}>{execution.output_preview}</p> : null}
            <Button size="sm"
              className="scheduling-open-conversation"
              variant="ghost"
              type="button"
              icon={<ExternalLink size={14} />}
              onClick={() => onOpenConversation(executorValue(agentId, execution.group_id), execution.conversation_id)}
            >{t('scheduling.openConversation')}</Button>
          </div>
          {execution.error ? <p className="scheduling-error"><AlertCircle size={14} />{execution.error}</p> : null}
        </article>;
      })}</div>}
    </div>
  </section>;
}

function HeartbeatExecutionHistory({
  executions,
  locale,
  t,
  heartbeat,
  agent,
  provider,
  onOpenConversation,
}: {
  executions: ConversationHeartbeatExecution[];
  locale: string;
  t: Translate;
  heartbeat: ConversationHeartbeat;
  agent?: Agent;
  provider?: ModelProvider;
  onOpenConversation: (agentId: string, conversationId: string) => void;
}) {
  return <section className="settings-card scheduling-history">
    <div className="card-header">
      <div className="settings-section-title"><h3><History size={16} />{t('scheduling.executions')}</h3></div>
    </div>
    <div className="card-body scheduling-history-body">
      {executions.length === 0 ? <p className="scheduling-muted">{t('scheduling.noExecutions')}</p> : <div className="scheduling-history-list">{executions.map((execution) => {
        const status = executionStatus(execution.status, t);
        return <article key={execution.id} className={`scheduling-history-row is-${status.kind}`}>
          <div className="scheduling-history-row-header">
            <div className="scheduling-history-meta">
              <span>{t('scheduling.agent')}: {execution.agent_name ?? (agent ? agentDisplayName(agent, t) : heartbeat.agent_id)}</span>
              <span>{t('scheduling.model')}: {execution.provider_name ?? provider?.name ?? agent?.model_provider_id ?? '—'} / {execution.model_id ?? agent?.model_id ?? '—'}</span>
              {execution.started_at ? <span>{t('scheduling.startedAt')}: {formatDate(execution.started_at, locale)}</span> : null}
              {execution.finished_at ? <span>{t('scheduling.finishedAt')}: {formatDate(execution.finished_at, locale)}</span> : null}
              {execution.started_at && execution.finished_at ? <span><Clock3 size={14} />{t('scheduling.duration')}: {formatDuration(execution.started_at, execution.finished_at, t)}</span> : null}
            </div>
            <div className="scheduling-history-status">
              <span className={`scheduling-status-badge is-${status.kind}`}><status.icon size={14} />{status.label}</span>
            </div>
          </div>
          <div className="scheduling-history-result">
            {execution.output_preview ? <p className="scheduling-output-preview" title={execution.output_preview}>{execution.output_preview}</p> : null}
            <Button size="sm"
              className="scheduling-open-conversation"
              variant="ghost"
              type="button"
              icon={<ExternalLink size={14} />}
              onClick={() => onOpenConversation(heartbeat.agent_id, heartbeat.conversation_id)}
            >{t('scheduling.openConversation')}</Button>
          </div>
          {execution.error ? <p className="scheduling-error"><AlertCircle size={14} />{execution.error}</p> : null}
        </article>;
      })}</div>}
    </div>
  </section>;
}

function executionStatus(status: string, t: Translate): { kind: 'completed' | 'failed' | 'cancelled' | 'running' | 'pending'; label: string; icon: typeof CheckCircle2 } {
  if (status === 'completed') return { kind: 'completed', label: t('scheduling.statusCompleted'), icon: CheckCircle2 };
  if (status === 'failed') return { kind: 'failed', label: t('scheduling.statusFailed'), icon: XCircle };
  if (status === 'cancelled') return { kind: 'cancelled', label: t('scheduling.statusCancelled'), icon: XCircle };
  if (status === 'running') return { kind: 'running', label: t('scheduling.statusRunning'), icon: Clock3 };
  return { kind: 'pending', label: t('scheduling.statusPending'), icon: Clock3 };
}

function agentName(agents: Agent[], id: string, t: Translate) {
  const agent = agents.find((item) => item.id === id);
  return agent ? agentDisplayName(agent, t) : id;
}
function formatDate(value: string, locale: string) { return new Date(value).toLocaleString(locale === 'zh' ? 'zh-CN' : 'en-US'); }
function formatDuration(start: string, finish: string, t: Translate) {
  const milliseconds = Math.max(0, new Date(finish).getTime() - new Date(start).getTime());
  if (milliseconds < 1000) return t('scheduling.durationMs', { ms: milliseconds });
  const seconds = milliseconds / 1000;
  if (seconds < 60) return t('scheduling.durationSeconds', { seconds: seconds.toFixed(1) });
  const minutes = Math.floor(seconds / 60);
  const remainder = Math.round(seconds % 60);
  return t('scheduling.durationMinutesSeconds', { minutes, seconds: remainder });
}
function parseInterval(value: string) { const match = value.trim().match(/^(\d+)\s*([smhd]?)$/i); if (!match) return 0; const unit = match[2].toLowerCase(); const multiplier = unit === 'd' ? 86400 : unit === 'h' ? 3600 : unit === 'm' ? 60 : 1; return Number(match[1]) * multiplier; }
function formatInterval(seconds: number) { if (seconds % 86400 === 0) return `${seconds / 86400}d`; if (seconds % 3600 === 0) return `${seconds / 3600}h`; if (seconds % 60 === 0) return `${seconds / 60}m`; return `${seconds}s`; }
function remainingUntil(value: string | null | undefined, now = Date.now()) {
  if (!value) return null;
  const timestamp = new Date(value).getTime();
  return Number.isFinite(timestamp) ? Math.max(0, timestamp - now) : null;
}
function formatCountdown(milliseconds: number | null) {
  if (milliseconds == null) return '—';
  const totalSeconds = Math.floor(milliseconds / 1000);
  const hours = Math.floor(totalSeconds / 3600);
  const minutes = Math.floor((totalSeconds % 3600) / 60);
  const seconds = totalSeconds % 60;
  return `${String(hours).padStart(2, '0')}:${String(minutes).padStart(2, '0')}:${String(seconds).padStart(2, '0')}`;
}
