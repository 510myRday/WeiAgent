import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, CheckCircle2, Clock3, ExternalLink, History, LoaderCircle, Play, RotateCcw, Square, Trash2 } from 'lucide-react';
import type { Agent, AssistantTask, AssistantTaskRun, ChatGroup, UpdateTaskPayload } from '../../types';
import { cancelTaskRun, deleteTask, listConversations, listTaskRuns, readTask, runTask, updateTask } from '../../api';
import { useI18n } from '../../i18n';
import { AutoSaveIndicator, Button, FormField, IconButton, PaneHeader, useFeedback } from '../../components/ui';
import { agentDisplayName } from '../../components/AgentListItem';
import { usePolling } from '../../hooks/usePolling';
import { useSessionState } from '../../hooks/useSessionState';
import { useBeforeUnloadGuard } from '../../hooks/useBeforeUnloadGuard';
import { useSerializedAutoSave, type AutoSaveStatus } from '../../hooks/useSerializedAutoSave';
import { formatTaskTime, parseTaskExecutor, taskDraft, taskPayload, taskRunPayload, TASK_TITLE_LIMIT, type TaskDraft } from './taskPresentation';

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
  const [loadError, setLoadError] = useState('');
  const [openingSource, setOpeningSource] = useState(false);
  const [busy, setBusy] = useState(false);
  const [autoSaveReady, setAutoSaveReady] = useState(false);
  const alive = useRef(true);
  const request = useRef(0);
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
  const running = Boolean(activeRun);
  const valid = Boolean(value.title.trim()) && [...value.title.trim()].length <= TASK_TITLE_LIMIT;
  useBeforeUnloadGuard(dirty);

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
      if (attempt === 1) toast.error(cause instanceof Error ? cause.message : t('tasks.saveFailed'));
    },
  });

  const refresh = useCallback(async () => {
    const version = ++request.current;
    const results = await Promise.allSettled([readTask(initialTaskSeq), listTaskRuns(initialTaskSeq)]);
    if (!alive.current || request.current !== version) return;
    const [taskResult, runsResult] = results;
    if (taskResult.status === 'fulfilled') {
      const nextTask = taskResult.value;
      setTask(nextTask);
      if (!dirtyRef.current) {
        setDraft(null);
        markPersisted(initialTaskSeq, serializeTask(nextTask));
      }
      setLoadError('');
    } else {
      setLoadError(taskResult.reason instanceof Error ? taskResult.reason.message : t('tasks.loadFailed'));
    }
    if (runsResult.status === 'fulfilled') { setRuns(runsResult.value); setRunsError(''); }
    else setRunsError(runsResult.reason instanceof Error ? runsResult.reason.message : t('tasks.loadFailed'));
    setRunsLoading(false);
  }, [initialTaskSeq, markPersisted, setDraft, t]);

  useEffect(() => {
    alive.current = true;
    void refresh();
    return () => { alive.current = false; request.current += 1; };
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
    if (!valid) throw new Error(t('tasks.titleRequired'));
    if (!await flushAutoSaveNow()) throw new Error(t('tasks.saveFailed'));
  }

  async function setStatus(status: 'open' | 'done') {
    await perform(async () => {
      await flushDraft();
      const updated = await updateTask(String(task.seq), { status } satisfies UpdateTaskPayload);
      if (alive.current) setTask(updated);
      await onChanged();
    });
  }
  async function run() {
    await perform(async () => {
      await flushDraft();
      const started = await runTask(String(task.seq), taskRunPayload(value.executor));
      if (alive.current) { setRuns((current) => [started, ...current.filter((item) => item.id !== started.id)]); setTask((current) => ({ ...current, status: 'doing' })); }
      toast.success(t('tasks.runStarted'));
      await Promise.all([refresh(), onChanged()]);
    }, t('tasks.runFailed'));
  }
  async function cancel(run: AssistantTaskRun) {
    await perform(async () => {
      await cancelTaskRun(String(task.seq), run.id);
      toast.success(t('tasks.runCancelled'));
      await Promise.all([refresh(), onChanged()]);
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
      const results = await Promise.allSettled(agents.map((agent) => listConversations(agent.id)));
      if (!alive.current) return;
      const conversation = results.flatMap((result) => result.status === 'fulfilled' ? result.value : []).find((item) => item.id === id);
      if (conversation) onOpenConversation(conversation.agent_id, id);
      else throw new Error(t('tasks.sourceUnavailable'));
    } catch (cause) { setError(cause instanceof Error ? cause.message : t('tasks.sourceUnavailable')); }
    finally { if (alive.current) setOpeningSource(false); }
  }
  const patch = (next: Partial<TaskDraft>) => setDraft({ ...value, ...next });
  const executor = parseTaskExecutor(value.executor);
  const unknownExecutor = executor
    ? executor.kind === 'group'
      ? !groups.some((group) => group.id === executor.id)
      : !agents.some((agent) => agent.id === executor.id)
    : false;
  const executorLabelForRun = (run: AssistantTaskRun) => {
    if (run.group_id) return groups.find((group) => group.id === run.group_id)?.name ?? t('tasks.unavailableGroup');
    return agents.find((agent) => agent.id === run.agent_id)?.name ?? run.agent_id;
  };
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
            <span className={`task-status task-status-${task.status}`}>{t(`tasks.status.${task.status}`)}</span>
            <span className="task-detail-created">
              <Clock3 size={15} aria-hidden="true" />
              {t('tasks.detail.createdAt', { time: formatTaskTime(task.created_at, locale) })}
            </span>
          </span>
        )}
        actions={(
          <>
            <AutoSaveIndicator status={displayedAutoSaveStatus} t={t} onRetry={() => void retryAutoSaveNow()} />
            <Button variant="secondary" icon={task.status === 'done' ? <RotateCcw size={16} /> : <CheckCircle2 size={16} />} disabled={busy || running || !valid || runsLoading || Boolean(runsError)} onClick={() => void setStatus(task.status === 'done' ? 'open' : 'done')}>
              {t(task.status === 'done' ? 'tasks.detail.reopen' : 'tasks.detail.complete')}
            </Button>
            <Button variant="danger" icon={<Trash2 size={16} />} disabled={busy || running || runsLoading || Boolean(runsError)} onClick={() => void remove()}>{t('common.delete')}</Button>
          </>
        )}
      />
      {error || loadError ? <div className="page-recovery" role="alert"><span>{error || loadError}</span><Button disabled={busy} onClick={() => { setError(''); void refresh(); }}>{t('common.retry')}</Button></div> : null}
      <div className="task-detail-grid">
        <form className="form-card entity-form task-editor-card" aria-label={t('tasks.detail.editTitle')} onSubmit={(event) => event.preventDefault()}>
          <PaneHeader
            variant="section"
            title={t('tasks.detail.editTitle')}
            actions={task.source_conversation_id && agents.length > 0 ? (
              <Button variant="ghost" size="sm" disabled={openingSource || busy} icon={<ExternalLink size={14} />} onClick={() => void openSource()}>{t('tasks.detail.sourceConversation')}</Button>
            ) : undefined}
          />
          <fieldset className="editor-fieldset entity-form" disabled={busy}>
            <FormField label={t('tasks.detail.titleLabel')} required error={!valid ? t('tasks.titleRequired') : undefined}>
              <input value={value.title} maxLength={TASK_TITLE_LIMIT} required onChange={(event) => patch({ title: event.target.value })} />
            </FormField>
            <FormField label={t('tasks.detail.notes')}>
              <textarea value={value.notes} maxLength={20_000} rows={6} placeholder={t('tasks.detail.notesPlaceholder')} onChange={(event) => patch({ notes: event.target.value })} />
            </FormField>
            <div className="form-grid two-column">
              <FormField label={t('tasks.detail.due')}><input type="datetime-local" value={value.dueAt} onChange={(event) => patch({ dueAt: event.target.value })} /></FormField>
              <FormField label={t('tasks.detail.remind')}><input type="datetime-local" value={value.remindAt} onChange={(event) => patch({ remindAt: event.target.value })} /></FormField>
            </div>
          </fieldset>
        </form>
        <aside className="form-card task-run-card" aria-label={t('tasks.detail.runTitle')}>
          <PaneHeader variant="section" title={t('tasks.detail.runTitle')} description={t('tasks.detail.runHint')} />
          {task.status === 'doing' && !running && !runsLoading && !runsError ? <p className="task-review-note"><CheckCircle2 size={16} aria-hidden="true" />{t('tasks.detail.reviewResult')}</p> : null}
          {running ? (
            <div className="task-run-progress" role="status">
              <LoaderCircle size={17} className="is-spinning" aria-hidden="true" />
              <span>{activeRun ? t('tasks.detail.runningWith', { name: executorLabelForRun(activeRun) }) : t('tasks.status.doing')}</span>
              {activeRun ? <Button variant="secondary" size="sm" icon={<Square size={13} />} disabled={busy} onClick={() => void cancel(activeRun)}>{t('tasks.detail.cancelRun')}</Button> : null}
            </div>
          ) : (
            <>
              <FormField label={t('tasks.detail.executor')} hint={!value.executor && task.status !== 'done' ? t('tasks.detail.executorRequired') : undefined}>
                <select value={value.executor} disabled={busy} onChange={(event) => patch({ executor: event.target.value })}>
                  <option value="">{t('tasks.detail.executorNone')}</option>
                  {unknownExecutor ? <option value={value.executor}>{executor?.kind === 'group' ? t('tasks.unavailableGroup') : t('tasks.unavailableAgent')}</option> : null}
                  <optgroup label={t('tasks.detail.executorGroups.agents')}>
                    {agents.map((agent) => <option value={agent.id} key={`agent:${agent.id}`}>{agentDisplayName(agent, t)}</option>)}
                  </optgroup>
                  <optgroup label={t('tasks.detail.executorGroups.groups')}>
                    {groups.length > 0
                      ? groups.map((group) => <option value={`group:${group.id}`} key={`group:${group.id}`}>{group.name}</option>)
                      : <option value="__no_group_chats__" disabled>{t('tasks.detail.executorGroups.emptyGroups')}</option>}
                  </optgroup>
                </select>
              </FormField>
              <FormField label={t('tasks.detail.instruction')} hint={t('tasks.detail.instructionHint')}>
                <textarea value={value.instruction} maxLength={10_000} rows={4} disabled={busy} onChange={(event) => patch({ instruction: event.target.value })} />
              </FormField>
              <Button variant="primary" icon={<Play size={16} />} disabled={busy || !valid || !value.executor || runsLoading || Boolean(runsError) || task.status === 'done'} onClick={() => void run()}>
                {task.status === 'done' ? t('tasks.detail.reopenToRun') : t('tasks.detail.run')}
              </Button>
            </>
          )}
        </aside>
        <section className="form-card task-runs-card">
          <PaneHeader variant="section" title={t('tasks.detail.runs')} actions={runs.length > 0 ? <span className="task-run-count">{runs.length}</span> : undefined} />
          {runsLoading ? <p className="form-field-hint" role="status">{t('sidebar.loading')}</p> : null}
          {runsError ? <div className="page-recovery" role="alert"><span>{runsError}</span><Button onClick={() => void refresh()}>{t('common.retry')}</Button></div> : null}
          {!runsLoading && !runsError && runs.length === 0 ? <p className="task-run-empty"><History size={15} aria-hidden="true" />{t('tasks.detail.noRuns')}</p> : null}
          <ol className="task-run-history">{runs.map((run) => (
            <li className="task-run-entry" key={run.id}>
              <div className="task-run-entry-meta"><span className={`task-status task-status-${run.status}`}>{t(`tasks.runStatus.${run.status}`, undefined, run.status)}</span><time dateTime={run.started_at}>{formatTaskTime(run.started_at, locale)}</time></div>
              <p className="task-run-agent">{executorLabelForRun(run)}</p>
              {run.error ? <p className="error-text">{run.error}</p> : null}
              {run.output_preview ? <p className="task-run-output">{run.output_preview}</p> : null}
              <Button variant="ghost" size="sm" icon={<ExternalLink size={14} />} onClick={() => onOpenConversation(run.group_id ? `group:${run.group_id}` : run.agent_id, run.conversation_id)}>{t('tasks.detail.openRun')}</Button>
            </li>
          ))}</ol>
        </section>
      </div>
    </section>
  );
}
