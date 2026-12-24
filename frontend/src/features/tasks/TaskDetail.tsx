import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { ArrowLeft, CheckCircle2, Clock3, ExternalLink, History, LoaderCircle, Play, RotateCcw, Square, Trash2 } from 'lucide-react';
import type { Agent, AssistantTask, AssistantTaskRun, ChatGroup, UpdateTaskPayload } from '../../types';
import { cancelTaskRun, deleteTask, listConversations, listTaskRuns, readTask, runTask, updateTask } from '../../api';
import { useI18n } from '../../i18n';
import { AutoSaveIndicator, Button, FormField, IconButton, PaneHeader, useFeedback } from '../../components/ui';
import { TaskExecutionFields, TaskScheduleFields } from './TaskScheduleFields';
import { TaskRunEntry } from './TaskRunEntry';
import { ExecutorOptions } from '../../components/ExecutorOptions';
import { usePolling } from '../../hooks/usePolling';
import { useSessionState } from '../../hooks/useSessionState';
import { useBeforeUnloadGuard } from '../../hooks/useBeforeUnloadGuard';
import { useSerializedAutoSave, type AutoSaveStatus } from '../../hooks/useSerializedAutoSave';
import { activeTaskSchedule, formatTaskTime, taskDraft, taskPayload, taskRunPayload, TASK_TITLE_LIMIT, type TaskDraft } from './taskPresentation';

interface TaskDetailProps {
  initialTask: AssistantTask;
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

export function TaskDetail({ initialTask, agents, groups, onChanged, onBack, onOpenConversation }: TaskDetailProps) {
  const { t, locale } = useI18n();
  const { toast, confirm } = useFeedback();
  const [task, setTask] = useState(initialTask);
  const taskSeq = String(task.seq);
  const initialTaskSeq = String(initialTask.seq);
  const [draft, setDraft] = useSessionState<TaskDraft | null>(`task-draft:${String(initialTask.seq)}`, null);
  const [runs, setRuns] = useState<AssistantTaskRun[]>([]);
  const [runsLoading, setRunsLoading] = useState(true);
  const [runsError, setRunsError] = useState('');
  const [error, setError] = useState('');
  const [rejectedTime, setRejectedTime] = useState<string>();
  const [loadError, setLoadError] = useState('');
  const [openingSource, setOpeningSource] = useState(false);
  const [busy, setBusy] = useState(false);
  const [autoSaveReady, setAutoSaveReady] = useState(false);
  const alive = useRef(true);
  const request = useRef(0);
  const runsRequest = useRef(0);
  const locked = useRef(false);
  const confirming = useRef(false);
  const value = useMemo(() => draft ?? taskDraft(task), [draft, task]);
  const draftSerialized = useMemo(() => serializeTaskDraft(value), [value]);
  const taskSerialized = useMemo(() => serializeTask(task), [task]);
  const dirty = draftSerialized !== taskSerialized;
  const draftSerializedRef = useRef(draftSerialized);
  const dirtyRef = useRef(dirty);
  draftSerializedRef.current = draftSerialized;
  dirtyRef.current = dirty;
  const activeRun = runs.find((run) => run.status === 'running');
  const recurring = value.schedule && value.schedule.rule.kind !== 'once' && task.status === 'open';
  const rule = value.schedule?.rule;
  const savedRule = task.schedule?.rule;
  // An existing occurrence may already have run. Validate only a newly selected time.
  const needsFutureTime = rule?.kind === 'once' && task.status === 'open' && Boolean(rule.at)
    && (savedRule?.kind !== 'once' || Date.parse(rule.at) !== Date.parse(savedRule.at))
    && (Date.parse(rule.at) <= Date.now() || rule.at === rejectedTime);
  const timingValid = !rule || (rule.kind === 'once' ? Number.isFinite(Date.parse(rule.at)) && !needsFutureTime
    : rule.kind === 'interval' ? Number.isInteger(rule.seconds) && rule.seconds >= 60 && rule.seconds <= 2592000
    : Boolean(rule.expression.trim() && rule.timezone.trim()));
  const timingError = timingValid ? undefined : t(needsFutureTime ? 'tasks.plan.futureTime' : 'tasks.plan.invalid');
  const titleHintId = useId();
  const executorHintId = useId();
  const titleLength = [...value.title.trim()].length;
  const invalidTitle = titleLength === 0 || titleLength > TASK_TITLE_LIMIT;
  const showExecutorHint = task.status === 'open' && !value.executor;
  const needsExecutor = showExecutorHint && Boolean(rule);
  const valid = !needsExecutor && timingValid && !invalidTitle;
  useBeforeUnloadGuard(dirty);

  const invalidTime = rule?.kind === 'once' && !timingValid ? rule.at : undefined;
  useEffect(() => {
    if (invalidTime === undefined || !timingError) return;
    const id = toast.error(timingError);
    return () => toast.dismiss(id);
  }, [invalidTime, timingError, toast]);

  const autoSaveItem = useMemo<PendingTaskSave | null>(() => {
    if (!autoSaveReady || !valid) return null;
    return { contextKey: taskSeq, serialized: draftSerialized, draft: value };
  }, [autoSaveReady, draftSerialized, taskSeq, valid, value]);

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

  const refreshRuns = useCallback(async () => {
    const version = ++runsRequest.current;
    try {
      const nextRuns = await listTaskRuns(initialTaskSeq);
      if (!alive.current || runsRequest.current !== version) return;
      setRuns(nextRuns);
      setRunsError('');
    } catch (cause) {
      if (!alive.current || runsRequest.current !== version) return;
      setRunsError(cause instanceof Error ? cause.message : t('tasks.loadFailed'));
    }
    setRunsLoading(false);
  }, [initialTaskSeq, t]);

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

  const refresh = useCallback(() => Promise.all([refreshTask(), refreshRuns()]), [refreshTask, refreshRuns]);

  useEffect(() => {
    alive.current = true;
    void refresh();
    return () => { alive.current = false; request.current += 1; runsRequest.current += 1; };
  }, [refresh]);
  usePolling(refresh, 6_000, !busy, false);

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
    catch (cause) { if (alive.current) setError(cause instanceof Error ? cause.message : fallback); }
    finally { locked.current = false; if (alive.current) setBusy(false); }
  }

  async function flushDraft() {
    if (needsExecutor) throw new Error(t('tasks.plan.executorRequired'));
    if (!valid) throw new Error(timingError ?? t('tasks.titleRequired'));
    if (!await flushAutoSaveNow()) throw new Error(t('tasks.saveFailed'));
  }

  async function setStatus(status: 'open' | 'done', occurrence = false) {
    await perform(async () => {
      await flushDraft();
      const patch: UpdateTaskPayload = occurrence ? { complete_occurrence: true } : { status };
      const updated = await updateTask(String(task.seq), patch);
      if (alive.current) {
        markPersisted(taskSeq, serializeTask(updated));
        setDraft(null);
        setTask(updated);
        if (occurrence) toast.success(t('tasks.plan.advanced'));
      }
      await onChanged();
    });
  }
  async function run() {
    await perform(async () => {
      await flushDraft();
      runsRequest.current += 1;
      const started = await runTask(String(task.seq), taskRunPayload(value.executor));
      if (alive.current) setRuns((current) => [started, ...current.filter((item) => item.id !== started.id)]);
      toast.success(t('tasks.runStarted'));
      void refreshRuns();
    }, t('tasks.runFailed'));
  }
  async function cancel(run: AssistantTaskRun) {
    await perform(async () => {
      runsRequest.current += 1;
      const cancelled = await cancelTaskRun(String(task.seq), run.id);
      if (alive.current) setRuns((current) => current.map((item) => item.id === run.id ? cancelled : item));
      toast.success(t('tasks.runCancelled'));
      void refreshRuns();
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
  const executorLabelForRun = (run: AssistantTaskRun) => {
    if (run.group_id) return groups.find((group) => group.id === run.group_id)?.name ?? t('tasks.unavailableGroup');
    return agents.find((agent) => agent.id === run.agent_id)?.name ?? run.agent_id;
  };
  const executorField = !activeRun && (
    <FormField className="task-hinted-field" label={t('tasks.detail.executor')} required={Boolean(rule) && task.status === 'open'}
      action={showExecutorHint && (
        <small id={executorHintId} className="task-field-warning">
          {t(rule ? 'tasks.plan.executorRequired' : 'tasks.detail.executorRequired')}
        </small>
      )}>
      <select value={value.executor} disabled={busy} aria-invalid={needsExecutor || undefined}
        aria-describedby={showExecutorHint ? executorHintId : undefined} onChange={(event) => patch({
          executor: event.target.value,
          schedule: value.schedule ? { ...value.schedule, conversation_id: null } : null,
        })}>
        <option value="">{t('tasks.detail.executorNone')}</option>
        <ExecutorOptions agents={agents} groups={groups} value={value.executor} />
      </select>
    </FormField>
  );
  const displayedAutoSaveStatus: AutoSaveStatus = valid ? autoSaveStatus : 'invalid';

  return (
    <section className="task-detail" aria-label={t('tasks.detail.title')}>
      <PaneHeader
        variant="page"
        showWorkspaceReturn={false}
        className="task-detail-header"
        leading={(
          <IconButton className="task-detail-back" variant="ghost" disabled={busy} onClick={onBack} label={t('tasks.backToTasks')}>
            <ArrowLeft size={18} />
          </IconButton>
        )}
        description={(
          <span className="task-detail-meta">
            <span className={`task-status task-status-${task.status}`}>{activeTaskSchedule(task) ? t('tasks.plan.automatic') : t(`tasks.status.${task.status}`)}</span>
            <span className="task-detail-created">
              <Clock3 size={15} aria-hidden="true" />
              {t('tasks.detail.createdAt', { time: formatTaskTime(task.created_at, locale) })}
            </span>
          </span>
        )}
        actions={(
          <>
            <AutoSaveIndicator status={displayedAutoSaveStatus} t={t} onRetry={() => void retryAutoSaveNow()} />
            <Button variant="secondary" icon={task.status === 'done' ? <RotateCcw size={16} /> : <CheckCircle2 size={16} />} disabled={busy || !valid} onClick={() => void setStatus(task.status === 'done' ? 'open' : 'done', Boolean(recurring))}>
              {t(task.status === 'done' ? 'tasks.detail.reopen' : recurring ? 'tasks.plan.complete' : 'tasks.detail.complete')}
            </Button>
            {recurring && <Button disabled={busy || !valid} onClick={() => void setStatus('done')}>{t('tasks.plan.end')}</Button>}
            <Button variant="danger" icon={<Trash2 size={16} />} disabled={busy || Boolean(activeRun) || runsLoading || Boolean(runsError)} onClick={() => void remove()}>{t('common.delete')}</Button>
          </>
        )}
      />
      {error || loadError ? <div className="page-recovery" role="alert"><span>{error || loadError}</span><Button disabled={busy} onClick={() => { setError(''); void refreshTask(); }}>{t('common.retry')}</Button></div> : null}
      <div className="task-detail-grid">
        <form className="form-card entity-form task-editor-card" aria-label={t('tasks.detail.editTitle')} onSubmit={(event) => event.preventDefault()}>
          <PaneHeader
            variant="section"
            title={t('tasks.detail.editTitle')}
            actions={task.source_conversation_id ? (
              <Button variant="ghost" size="sm" disabled={openingSource || busy} icon={<ExternalLink size={14} />} onClick={() => void openSource()}>{t('tasks.detail.sourceConversation')}</Button>
            ) : <span className="task-status">{t('tasks.detail.manualCreation')}</span>}
          />
          <fieldset className="editor-fieldset entity-form" disabled={busy}>
            <FormField className="task-hinted-field" label={t('tasks.detail.titleLabel')} required
              action={invalidTitle && <small id={titleHintId} className="task-field-warning" role="alert">{t('tasks.titleRequired')}</small>}>
              <input value={value.title} maxLength={TASK_TITLE_LIMIT} required aria-invalid={invalidTitle || undefined}
                aria-describedby={invalidTitle ? titleHintId : undefined} onChange={(event) => patch({ title: event.target.value })} />
            </FormField>
            <FormField label={t('tasks.detail.notes')}>
              <textarea value={value.notes} maxLength={20_000} rows={4} placeholder={t('tasks.detail.notesPlaceholder')} onChange={(event) => patch({ notes: event.target.value })} />
            </FormField>
          </fieldset>
          <TaskScheduleFields plan={value.schedule} invalidTime={invalidTime !== undefined} disabled={busy || task.status === 'done' || Boolean(activeRun)}
            onChange={(schedule) => patch({ schedule })} />
          {rule?.kind !== 'once' && timingError && <p className="error-text" role="alert">{timingError}</p>}
          {rule && executorField}
        </form>
        <aside className="form-card task-run-card" aria-label={t('tasks.detail.runTitle')}>
          <PaneHeader variant="section" title={t('tasks.detail.runTitle')} description={t('tasks.detail.runHint')} />
          {activeRun ? (
            <div className="task-run-progress" role="status">
              <LoaderCircle size={17} className="is-spinning" aria-hidden="true" />
              <span>{t('tasks.detail.runningWith', { name: executorLabelForRun(activeRun) })}</span>
              <Button variant="secondary" size="sm" icon={<Square size={13} />} disabled={busy} onClick={() => void cancel(activeRun)}>{t('tasks.detail.cancelRun')}</Button>
            </div>
          ) : (
            <>
              {!rule && executorField}
              <FormField label={t('tasks.detail.instruction')} hint={t('tasks.detail.instructionHint')}>
                <textarea value={value.instruction} maxLength={100_000} rows={4} disabled={busy} onChange={(event) => patch({ instruction: event.target.value })} />
              </FormField>
              <TaskExecutionFields plan={value.schedule} executor={value.executor} disabled={busy || task.status === 'done'}
                onChange={(schedule) => patch({ schedule })} />
              <footer className="task-execution-actions">
                <Button variant="primary" icon={<Play size={16} />} disabled={busy || !valid || !value.executor || runsLoading || Boolean(runsError) || task.status === 'done'} onClick={() => void run()}>
                  {task.status === 'done' ? t('tasks.detail.reopenToRun') : t('tasks.detail.run')}
                </Button>
              </footer>
            </>
          )}
        </aside>
        <section className="form-card task-runs-card">
          <PaneHeader variant="section" title={t('tasks.detail.runs')} actions={runs.length > 0 ? <span className="task-run-count">{runs.length}</span> : undefined} />
          {runsLoading ? <p className="form-field-hint" role="status">{t('sidebar.loading')}</p> : null}
          {runsError ? <div className="page-recovery" role="alert"><span>{runsError}</span><Button onClick={() => void refreshRuns()}>{t('common.retry')}</Button></div> : null}
          {!runsLoading && !runsError && runs.length === 0 ? <p className="task-run-empty"><History size={15} aria-hidden="true" />{t('tasks.detail.noRuns')}</p> : null}
          <ol className="task-run-history">
            {runs.map((run) => (
              <TaskRunEntry key={run.id} run={run} executor={executorLabelForRun(run)} onOpenConversation={onOpenConversation} />
            ))}
          </ol>
        </section>
      </div>
    </section>
  );
}
