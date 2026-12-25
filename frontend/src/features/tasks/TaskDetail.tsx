import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { ArrowLeft, CheckCircle2, Clock3, ExternalLink, History, LoaderCircle, Play, RotateCcw, Square, Trash2 } from 'lucide-react';
import type { Agent, AssistantTask, AssistantTaskRun, ChatGroup, TaskKind } from '../../types';
import { cancelTaskRun, createTask, deleteTask, listConversations, listTaskRuns, readTask, runTask, updateTask } from '../../api';
import { useI18n } from '../../i18n';
import { AutoSaveIndicator, Button, FormField, IconButton, PaneHeader, Toggle, useFeedback } from '../../components/ui';
import { TaskConversationField, TaskNotificationField, TaskScheduleFields } from './TaskScheduleFields';
import { TaskKindMenu } from './TaskKindMenu';
import { TaskRunEntry } from './TaskRunEntry';
import { ExecutorOptions } from '../../components/ExecutorOptions';
import { OlderExecutions } from '../../components/OlderExecutions';
import { useExecutionHistory } from '../../hooks/useExecutionHistory';
import { usePolling } from '../../hooks/usePolling';
import { useSessionState } from '../../hooks/useSessionState';
import { useBeforeUnloadGuard } from '../../hooks/useBeforeUnloadGuard';
import { useSerializedAutoSave, type AutoSaveStatus } from '../../hooks/useSerializedAutoSave';
import { activeTaskSchedule, formatTaskTime, taskDraft, taskPayload, taskRunPayload, TASK_TITLE_LIMIT, type TaskDraft } from './taskPresentation';

interface TaskDetailProps {
  initialTask: AssistantTask;
  setup?: { original?: AssistantTask };
  onConvert: (kind: TaskKind, task: AssistantTask) => void;
  onConfigured: (task: AssistantTask) => void;
  agents: Agent[];
  groups: ChatGroup[];
  onChanged: () => Promise<void>;
  onBack: () => void;
  onOpenConversation: (scopeId: string, conversationId: string) => void;
}

type PendingTaskSave = {
  contextKey: string;
  serialized: string;
  draft: TaskDraft;
};

function serializeTaskDraft(draft: TaskDraft) {
  return JSON.stringify(taskPayload(draft));
}

function serializeTask(task: AssistantTask) {
  return serializeTaskDraft(taskDraft(task));
}

export function TaskDetail({ setup, onConvert, onConfigured, initialTask, agents, groups, onChanged, onBack, onOpenConversation }: TaskDetailProps) {
  const { t, locale } = useI18n();
  const { toast, confirm } = useFeedback();
  const [task, setTask] = useState(initialTask);
  const taskSeq = String(task.seq);
  const initialTaskSeq = String(initialTask.seq);
  const [savedDraft, setSavedDraft] = useSessionState<TaskDraft | null>(`task-v2:${initialTaskSeq}:${initialTask.kind ?? 'legacy'}`, null);
  const [setupDraft, setSetupDraft] = useState<TaskDraft | null>(null);
  const [draft, setDraft] = setup ? [setupDraft, setSetupDraft] : [savedDraft, setSavedDraft];
  const [error, setError] = useState('');
  const [rejectedTime, setRejectedTime] = useState<string>();
  const [loadError, setLoadError] = useState('');
  const [openingSource, setOpeningSource] = useState(false);
  const [busy, setBusy] = useState(false);
  const [autoSaveReady, setAutoSaveReady] = useState(false);
  const alive = useRef(true);
  const request = useRef(0);
  const locked = useRef(false);
  const confirming = useRef(false);
  const value = useMemo(() => draft ?? taskDraft(task), [draft, task]);
  const { kind } = value;
  const todo = kind === 'todo';
  const scheduled = kind === 'scheduled';
  const ended = scheduled && task.status === 'done';
  const enabled = Boolean(activeTaskSchedule(task));
  const conversationId = value.schedule ? value.schedule.conversation_id : value.conversation;
  const draftSerialized = useMemo(() => serializeTaskDraft(value), [value]);
  const taskSerialized = useMemo(() => serializeTask(task), [task]);
  const dirty = draftSerialized !== taskSerialized;
  const draftSerializedRef = useRef(draftSerialized);
  const dirtyRef = useRef(dirty);
  draftSerializedRef.current = draftSerialized;
  dirtyRef.current = dirty;
  const { items: runs, loading: runsLoading, error: runsError, refresh: refreshRuns, invalidate, updateRun, more } =
    useExecutionHistory(setup || todo ? undefined : initialTaskSeq, listTaskRuns, t('tasks.loadFailed'));
  const activeRun = runs.find((run) => run.status === 'running');
  const rule = value.schedule?.rule;
  const savedRule = task.schedule?.rule;
  // An existing occurrence may already have run. Validate only a newly selected time.
  const needsFutureTime = rule?.kind === 'once' && task.status === 'open' && Boolean(rule.at)
    && (setup || savedRule?.kind !== 'once' || Date.parse(rule.at) !== Date.parse(savedRule.at))
    && (Date.parse(rule.at) <= Date.now() || rule.at === rejectedTime);
  const timingValid = !rule || (rule.kind === 'once' ? Number.isFinite(Date.parse(rule.at)) && !needsFutureTime
    : rule.kind === 'interval' ? Number.isInteger(rule.seconds) && rule.seconds >= 60 && rule.seconds <= 2592000
    : Boolean(rule.expression.trim() && rule.timezone.trim()));
  const timingError = timingValid ? undefined : t(needsFutureTime ? 'tasks.plan.futureTime' : 'tasks.plan.invalid');
  const titleHintId = useId();
  const executorHintId = useId();
  const runHintId = useId();
  const titleLength = [...value.title.trim()].length;
  const invalidTitle = titleLength === 0 || titleLength > TASK_TITLE_LIMIT;
  const showTitleError = invalidTitle && (!setup || !!value.title);
  const needsExecutor = !todo && !value.executor;
  const showExecutorError = needsExecutor && (!setup || !!value.title);
  const valid = !needsExecutor && timingValid && !invalidTitle;
  useBeforeUnloadGuard(dirty);

  const invalidTime = rule?.kind === 'once' && !timingValid ? rule.at : undefined;
  useEffect(() => {
    if (invalidTime === undefined || !timingError) return;
    const id = toast.error(timingError);
    return () => toast.dismiss(id);
  }, [invalidTime, timingError, toast]);

  const autoSaveItem = useMemo<PendingTaskSave | null>(() => {
    if (setup || !autoSaveReady || !valid) return null;
    return { contextKey: taskSeq, serialized: draftSerialized, draft: value };
  }, [autoSaveReady, draftSerialized, taskSeq, valid, value, setup]);

  const {
    status: autoSaveStatus,
    retryNow: retryAutoSaveNow,
    flushNow: flushAutoSaveNow,
    markPersisted,
    resetContext,
  } = useSerializedAutoSave<PendingTaskSave>({
    contextKey: taskSeq,
    enabled: Boolean(autoSaveItem),
    invalid: !valid,
    item: autoSaveItem,
    persist: async (item) => {
      // Discard a poll response that started before this local save so older
      // server state cannot overwrite the just-saved draft.
      request.current += 1;
      const updated = await updateTask(item.contextKey, taskPayload(item.draft));
      request.current += 1;
      if (!alive.current) return;
      setTask(updated);
      const savedSerialized = serializeTask(updated);
      if (draftSerializedRef.current === item.serialized || draftSerializedRef.current === savedSerialized) {
        setDraft(null);
      }
    },
    onSaved: async () => {
      await onChanged().catch(() => undefined);
    },
    onError: (cause, attempt) => {
      // The server clock can pass the selected time during the save debounce.
      if (rule?.kind === 'once' && cause instanceof Error && cause.message.endsWith('choose a future execution time')) {
        setRejectedTime(rule.at);
        return;
      }
      if (attempt === 1) toast.error(cause instanceof Error ? cause.message : t('tasks.saveFailed'));
    },
  });

  const refreshTask = useCallback(async () => {
    const version = ++request.current;
    try {
      const nextTask = await readTask(initialTaskSeq);
      if (!alive.current || request.current !== version) return;
      setTask(nextTask);
      if (!dirtyRef.current) {
        setDraft(null);
        markPersisted(initialTaskSeq, serializeTask(nextTask));
      }
      setLoadError('');
    } catch (cause) {
      if (!alive.current || request.current !== version) return;
      setLoadError(cause instanceof Error ? cause.message : t('tasks.loadFailed'));
    }
  }, [initialTaskSeq, markPersisted, setDraft, t]);

  const refresh = useCallback(() => Promise.all([refreshTask(), todo ? null : refreshRuns()]), [refreshTask, refreshRuns, todo]);

  useEffect(() => {
    alive.current = true;
    if (!setup) void refreshTask();
    return () => { alive.current = false; request.current += 1; };
  }, [refreshTask, setup]);
  usePolling(refresh, activeRun ? 2500 : 6000, !setup && !busy, false);

  const initialSerialized = useMemo(() => serializeTask(initialTask), [initialTask]);
  useEffect(() => {
    markPersisted(initialTaskSeq, initialSerialized);
    setAutoSaveReady(true);
  }, [initialSerialized, initialTaskSeq, markPersisted]);

  async function perform(operation: () => Promise<void>, fallback = t('tasks.saveFailed')) {
    if (locked.current) return;
    locked.current = true;
    request.current += 1;
    setBusy(true);
    setError('');
    try { await operation(); }
    catch (cause) {
      if (!alive.current) return;
      const message = cause instanceof Error ? cause.message : fallback;
      if (rule?.kind === 'once' && message.endsWith('choose a future execution time')) setRejectedTime(rule.at);
      else setError(message);
    }
    finally { locked.current = false; if (alive.current) setBusy(false); }
  }

  async function flushDraft() {
    if (needsExecutor) throw new Error(t('tasks.plan.executorRequired'));
    if (!valid) throw new Error(timingError ?? t('tasks.titleRequired'));
    if (!await flushAutoSaveNow()) throw new Error(t('tasks.saveFailed'));
  }

  async function configure() {
    if (!setup || !valid) return;
    if (rule?.kind === 'once' && Date.parse(rule.at) <= Date.now()) {
      setRejectedTime(rule.at);
      return;
    }
    await perform(async () => {
      const payload = taskPayload(value);
      const saved = setup.original ? await updateTask(taskSeq, payload) : await createTask(payload);
      if (!alive.current) return;
      setSavedDraft(null);
      toast.success(setup.original ? t('tasks.converted', { kind: t(`tasks.singular.${kind}`) }) : t('tasks.created'));
      onConfigured(saved);
    });
  }

  async function goBack() {
    if (setup && dirty && !await confirm({ title: t('tasks.discard'), message: t('tasks.discardHint'), confirmLabel: t('tasks.discard') })) return;
    if (!setup && dirty && valid) {
      await perform(async () => { await flushDraft(); onBack(); });
    } else onBack();
  }

  async function convert(next: TaskKind) {
    await perform(async () => {
      if (dirty) await flushDraft();
      if (alive.current) onConvert(next, { ...task, ...taskPayload(value), schedule: value.schedule });
    });
  }

  async function changeStatus() {
    await perform(async () => {
      await flushDraft();
      if (scheduled && !enabled && rule?.kind === 'once' && Date.parse(rule.at) <= Date.now()) {
        throw new Error(t('tasks.pausedPast'));
      }
      const updated = await updateTask(taskSeq, scheduled ? { schedule_enabled: !enabled }
        : { status: task.status === 'done' ? 'open' : 'done' });
      if (alive.current) {
        markPersisted(taskSeq, serializeTask(updated));
        setDraft(null);
        setTask(updated);
      }
      await onChanged();
    });
  }
  async function run() {
    await perform(async () => {
      await flushDraft();
      invalidate();
      const started = await runTask(String(task.seq), taskRunPayload(value.executor, value.schedule ? null : conversationId));
      if (alive.current) updateRun(started);
      toast.success(t('tasks.runStarted'));
      void refreshRuns();
      void onChanged();
    }, t('tasks.runFailed'));
  }
  async function cancel(run: AssistantTaskRun) {
    await perform(async () => {
      invalidate();
      const cancelled = await cancelTaskRun(String(task.seq), run.id);
      if (alive.current) updateRun(cancelled);
      toast.success(t('tasks.runCancelled'));
      void refreshRuns();
      void onChanged();
    }, t('tasks.cancelFailed'));
  }
  async function remove() {
    if (locked.current || confirming.current) return;
    confirming.current = true;
    try {
      if (!await confirm({ title: t('tasks.deleteTitle'), message: t('tasks.deleteConfirm', { title: task.title }), confirmLabel: t('common.delete'), tone: 'danger' })) return;
      await perform(async () => {
        resetContext(String(task.seq));
        try {
          await deleteTask(String(task.seq));
        } catch (cause) {
          if (alive.current) setDraft({ ...value });
          throw cause;
        }
        if (alive.current) setDraft(null);
        await onChanged();
        onBack();
      }, t('tasks.deleteFailed'));
    } finally { confirming.current = false; }
  }
  async function openSource() {
    const id = task.source_conversation_id;
    if (!id || openingSource) return;
    setOpeningSource(true);
    try {
      // An executor can differ from the agent that owns the source conversation.
      const scopes = [...groups.map((group) => 'group:' + group.id), ...agents.map((agent) => agent.id)];
      const results = await Promise.allSettled(scopes.map(listConversations));
      if (!alive.current) return;
      const owner = results.findIndex((result) => result.status === 'fulfilled' && result.value.some((item) => item.id === id));
      if (owner >= 0) onOpenConversation(scopes[owner], id);
      else throw new Error(t('tasks.sourceUnavailable'));
    } catch (cause) { setError(cause instanceof Error ? cause.message : t('tasks.sourceUnavailable')); }
    finally { if (alive.current) setOpeningSource(false); }
  }
  const patch = (next: Partial<TaskDraft>) => setDraft({ ...value, ...next });
  function selectConversation(id: string | null) {
    if (value.schedule) patch({ schedule: { ...value.schedule, conversation_id: id } });
    else patch({ conversation: id });
  }
  function selectNotification(id: string | null) {
    if (value.schedule) patch({ schedule: { ...value.schedule, notify_channel_id: id } });
    else patch({ notification: id });
  }
  const executorLabelForRun = (run: AssistantTaskRun) => {
    if (run.group_id) return groups.find((group) => group.id === run.group_id)?.name ?? t('tasks.unavailableGroup');
    return agents.find((agent) => agent.id === run.agent_id)?.name ?? run.agent_id;
  };
  const runHint = !rule ? t('tasks.detail.runHint') : ended ? t('tasks.endedHint') : !enabled ? t('tasks.pausedHint')
    : rule.kind === 'once' ? t('tasks.detail.onceHint') : t('tasks.detail.repeatHint');
  const completionLabel = t(task.status === 'done' ? 'tasks.detail.reopen' : 'tasks.detail.complete');
  const setupTitle = t(setup?.original ? 'tasks.convertTo' : 'tasks.newTask', { kind: t(`tasks.singular.${kind}`) });
  const setupLabel = t(setup?.original ? 'tasks.confirmConvert' : scheduled ? 'tasks.createScheduled' : 'tasks.createManual');
  const displayedAutoSaveStatus: AutoSaveStatus = valid ? autoSaveStatus : 'invalid';

  return (
    <section className="task-detail" aria-label={t('tasks.detail.title')}>
      <PaneHeader
        variant="section"
        className="task-detail-header"
        leading={(
          <IconButton className="task-detail-back" variant="ghost" disabled={busy} onClick={() => void goBack()} label={t('tasks.backToTasks')}>
            <ArrowLeft size={18} />
          </IconButton>
        )}
        description={(
          <span className="task-detail-meta">
            {setup ? <strong>{setupTitle}</strong> : <>
              <span className="task-status">{todo ? t(`tasks.status.${task.status}`) : t(`tasks.kind.${kind}`)}</span>
              <span className="task-detail-created">
                <Clock3 size={15} aria-hidden="true" />
                {t('tasks.detail.createdAt', { time: formatTaskTime(task.created_at, locale) })}
              </span>
              <AutoSaveIndicator persistent status={displayedAutoSaveStatus} t={t} onRetry={() => void retryAutoSaveNow()} />
            </>}
          </span>
        )}
        actions={setup ? (
          <Button variant="primary" disabled={busy || !valid} onClick={() => void configure()}>
            {busy ? t('common.saving') : setupLabel}
          </Button>
        ) : (
          <>
            {todo && <Button variant="secondary" title={completionLabel} aria-label={completionLabel}
              icon={task.status === 'done' ? <RotateCcw size={16} /> : <CheckCircle2 size={16} />}
              disabled={busy || !valid} onClick={() => void changeStatus()}>{completionLabel}</Button>}
            {scheduled && (ended ? <span className="task-status">{t('tasks.ended')}</span> :
              <span className="task-detail-toggle">
                <span>{t(enabled ? 'tasks.enabled' : 'tasks.paused')}</span>
                <Toggle label={t(enabled ? 'tasks.pause' : 'tasks.resume')} title={enabled ? t('tasks.stopHint') : t('tasks.resume')} disabled={busy || !valid}
                  checked={enabled} onChange={() => void changeStatus()} />
              </span>)}
            <TaskKindMenu kind={kind} convert disabled={busy || (dirty && !valid) || Boolean(activeRun) || (!todo && (runsLoading || Boolean(runsError)))}
              onSelect={(next) => void convert(next)} />
            <Button variant="danger" title={t('common.delete')} aria-label={t('common.delete')} icon={<Trash2 size={16} />}
              disabled={busy || Boolean(activeRun) || (!todo && (runsLoading || Boolean(runsError)))} onClick={() => void remove()}>{t('common.delete')}</Button>
          </>
        )}
      />
      {error && <p className="error-text" role="alert">{error}</p>}
      {!setup && loadError ? <div className="page-recovery" role="alert"><span>{loadError}</span><Button disabled={busy} onClick={() => void refreshTask()}>{t('common.retry')}</Button></div> : null}
      <form className="form-card task-editor-card" aria-label={t('tasks.detail.editTitle')} onSubmit={(event) => event.preventDefault()}>
        {setup && <p className="task-setup-hint">{setup.original
          ? t(setup.original.schedule ? 'tasks.convertHint' : 'tasks.convertKeep') : t(`tasks.kindHint.${kind}`)}</p>}
        <div className="task-editor-fields">
          <section className="entity-form task-content">
            <PaneHeader
              variant="section"
              title={t('tasks.detail.editTitle')}
              actions={setup ? undefined : task.source_conversation_id ? (
                <Button variant="ghost" size="sm" disabled={openingSource || busy} icon={<ExternalLink size={14} />} onClick={() => void openSource()}>{t('tasks.detail.sourceConversation')}</Button>
              ) : <span className="task-status">{t('tasks.detail.manualCreation')}</span>}
            />
            <fieldset className="editor-fieldset entity-form" disabled={busy}>
              <FormField className="task-hinted-field" label={t('tasks.detail.titleLabel')} required
                action={showTitleError && <small id={titleHintId} className="task-field-warning" role="alert">{t('tasks.titleRequired')}</small>}>
                <input value={value.title} maxLength={TASK_TITLE_LIMIT} required aria-invalid={showTitleError || undefined}
                  aria-describedby={showTitleError ? titleHintId : undefined} onChange={(event) => patch({ title: event.target.value })} />
              </FormField>
              <FormField className="task-notes" label={t('tasks.detail.notes')}>
                <textarea value={value.notes} maxLength={20_000} rows={3} placeholder={t('tasks.detail.notesPlaceholder')} onChange={(event) => patch({ notes: event.target.value })} />
              </FormField>
            </fieldset>
          </section>
          {!todo && <section className="entity-form task-execution" aria-label={t('tasks.detail.runTitle')}>
            <PaneHeader variant="section" title={t('tasks.detail.runTitle')} />
            {activeRun ? (
              <div className="task-run-progress" role="status">
                <LoaderCircle size={17} className="is-spinning" aria-hidden="true" />
                <span>{t('tasks.detail.runningWith', { name: executorLabelForRun(activeRun) })}</span>
                <Button variant="secondary" size="sm" icon={<Square size={13} />} disabled={busy} onClick={() => void cancel(activeRun)}>{t('tasks.detail.cancelRun')}</Button>
              </div>
            ) : (
              <>
                <FormField className="task-hinted-field" label={t('tasks.detail.executor')} required
                  action={showExecutorError && (
                    <small id={executorHintId} className="task-field-warning">
                      {t('tasks.plan.executorRequired')}
                    </small>
                  )}>
                  <select required value={value.executor} disabled={busy} aria-invalid={showExecutorError || undefined}
                    aria-describedby={showExecutorError ? executorHintId : undefined} onChange={(event) => {
                      patch({
                        conversation: null,
                        executor: event.target.value,
                        schedule: value.schedule ? { ...value.schedule, conversation_id: null } : null,
                      });
                    }}>
                    <option value="">{t(task.status === 'open' ? 'tasks.detail.executorPlaceholder' : 'tasks.detail.executorNone')}</option>
                    <ExecutorOptions agents={agents} groups={groups} value={value.executor} />
                  </select>
                </FormField>
                <TaskConversationField key={value.executor} executor={value.executor} value={conversationId}
                  disabled={busy} onChange={selectConversation} />
                <TaskNotificationField value={value.schedule ? value.schedule.notify_channel_id : value.notification}
                  disabled={busy} onChange={selectNotification} />
                <FormField label={t('tasks.detail.instruction')}>
                  <textarea placeholder={t('tasks.detail.instructionHint')} value={value.instruction} maxLength={100_000} rows={2} disabled={busy} onChange={(event) => patch({ instruction: event.target.value })} />
                </FormField>
              </>
            )}
          </section>}
        </div>
        {scheduled && value.schedule && <TaskScheduleFields plan={value.schedule} invalidTime={invalidTime !== undefined} disabled={busy || task.status === 'done' || Boolean(activeRun)}
          onChange={(schedule) => patch({ schedule })} />}
        {rule?.kind !== 'once' && timingError && <p className="error-text" role="alert">{timingError}</p>}
        {!todo && !activeRun && !setup && (
          <footer className="task-execution-actions">
            <p className="form-field-hint" id={runHintId}>{runHint}</p>
            <Button variant={rule ? 'secondary' : 'primary'} icon={<Play size={16} />} aria-describedby={runHintId}
              disabled={busy || !valid || !value.executor || runsLoading || Boolean(runsError)}
              onClick={() => void run()}>{t('tasks.detail.run')}</Button>
          </footer>
        )}
      </form>
      {!setup && !todo && <section className="form-card task-runs-card" aria-label={t('tasks.detail.runs')}>
        <PaneHeader variant="section" title={t('tasks.detail.runs')} actions={runs.length > 0 ? <span className="task-run-count">{runs.length}{more.hasMore && '+'}</span> : undefined} />
        {runsLoading ? <p className="form-field-hint" role="status">{t('sidebar.loading')}</p> : null}
        {runsError ? <div className="page-recovery" role="alert"><span>{runsError}</span><Button onClick={() => void refreshRuns()}>{t('common.retry')}</Button></div> : null}
        {!runsLoading && !runsError && runs.length === 0 ? <p className="task-run-empty"><History size={15} aria-hidden="true" />{t('tasks.detail.noRuns')}</p> : null}
        <ol className="task-run-history">
          {runs.map((run) => (
            <TaskRunEntry key={run.id} run={run} executor={executorLabelForRun(run)} onOpenConversation={onOpenConversation} />
          ))}
        </ol>
        <OlderExecutions {...more} />
      </section>}
    </section>
  );
}
