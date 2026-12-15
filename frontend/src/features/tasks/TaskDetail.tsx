import { useEffect, useMemo, useState } from 'react';
import {
  AlertCircle,
  ArrowLeft,
  CheckCircle2,
  ExternalLink,
  Play,
  RotateCcw,
  Save,
  Square,
  Trash2,
} from 'lucide-react';

import type {
  Agent,
  AssistantTask,
  AssistantTaskRun,
  UpdateTaskPayload,
} from '../../types';
import { useI18n } from '../../i18n';
import { Button, FormField } from '../../components/ui';
import { agentDisplayName } from '../../components/AgentListItem';

interface TaskDetailProps {
  task: AssistantTask;
  agents: Agent[];
  runs: AssistantTaskRun[];
  saving: boolean;
  running: boolean;
  runsLoading: boolean;
  error: string;
  onSave: (payload: UpdateTaskPayload) => Promise<void>;
  onDelete: () => void;
  onRun: (agentId: string | undefined) => Promise<void>;
  onCancelRun: (run: AssistantTaskRun) => Promise<void>;
  onReopen: () => Promise<void>;
  onComplete: () => Promise<void>;
  onOpenConversation: (agentId: string, conversationId: string) => void;
  onBack: () => void;
}

function toLocalInput(value: string | null): string {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  const pad = (part: number) => String(part).padStart(2, '0');
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
}

function fromLocalInput(value: string): string | null {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime()) ? null : date.toISOString();
}

function formatDateTime(value: string | null, locale: string): string {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return value;
  return new Intl.DateTimeFormat(locale === 'zh' ? 'zh-CN' : 'en-US', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  }).format(date);
}

export function TaskDetail({
  task,
  agents,
  runs,
  saving,
  running,
  runsLoading,
  error,
  onSave,
  onDelete,
  onRun,
  onCancelRun,
  onReopen,
  onComplete,
  onOpenConversation,
  onBack,
}: TaskDetailProps) {
  const { t, locale } = useI18n();
  const [title, setTitle] = useState(task.title);
  const [notes, setNotes] = useState(task.notes);
  const [dueAt, setDueAt] = useState(toLocalInput(task.due_at));
  const [remindAt, setRemindAt] = useState(toLocalInput(task.remind_at));
  const [executorAgentId, setExecutorAgentId] = useState(task.executor_agent_id ?? '');
  const [instruction, setInstruction] = useState(task.default_instruction);
  const [runAgentId, setRunAgentId] = useState(task.executor_agent_id ?? '');

  useEffect(() => {
    setTitle(task.title);
    setNotes(task.notes);
    setDueAt(toLocalInput(task.due_at));
    setRemindAt(toLocalInput(task.remind_at));
    setExecutorAgentId(task.executor_agent_id ?? '');
    setInstruction(task.default_instruction);
    setRunAgentId(task.executor_agent_id ?? '');
  // Reset the draft only when the selected task or its saved revision changes.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [task.id, task.updated_at]);

  const dirty = useMemo(() => (
    title !== task.title
    || notes !== task.notes
    || dueAt !== toLocalInput(task.due_at)
    || remindAt !== toLocalInput(task.remind_at)
    || executorAgentId !== (task.executor_agent_id ?? '')
    || instruction !== task.default_instruction
  ), [dueAt, executorAgentId, instruction, notes, remindAt, task, title]);

  const activeRun = runs.find((run) => run.status === 'running');
  const sourceConversationId = task.source_conversation_id;

  function save() {
    const payload: UpdateTaskPayload = {
      title: title.trim() || task.title,
      notes,
      due_at: fromLocalInput(dueAt),
      remind_at: fromLocalInput(remindAt),
      executor_agent_id: executorAgentId || null,
      default_instruction: instruction,
    };
    void onSave(payload);
  }

  return (
    <section className="task-detail" aria-label={t('tasks.detail.title')}>
      <header className="task-detail-header">
        <Button className="main-back-button task-mobile-back" variant="ghost" type="button" onClick={onBack} icon={<ArrowLeft size={17} />}>
          {t('common.back')}
        </Button>
        <div className="task-detail-heading">
          <div className="task-detail-meta">
            <span className={`task-status task-status-${task.status}`}>{t(`tasks.status.${task.status}`)}</span>
            <span className="task-id">#{task.public_id}</span>
            <span>{t(`tasks.source.${task.source}`)}</span>
            {task.due_at ? <span>{formatDateTime(task.due_at, locale)}</span> : null}
          </div>
          <h2>{task.title}</h2>
        </div>
        <div className="task-detail-actions">
          {task.status === 'done' ? (
            <Button variant="secondary" type="button" icon={<RotateCcw size={16} />} disabled={saving || running} onClick={() => void onReopen()}>
              {t('tasks.detail.reopen')}
            </Button>
          ) : (
            <Button variant="secondary" type="button" icon={<CheckCircle2 size={16} />} disabled={saving || running} onClick={() => void onComplete()}>
              {t('tasks.detail.complete')}
            </Button>
          )}
          <Button variant="danger" type="button" icon={<Trash2 size={16} />} disabled={saving || running} onClick={onDelete}>
            {t('common.delete')}
          </Button>
        </div>
      </header>

      {error ? <div className="page-recovery" role="alert"><span>{error}</span></div> : null}

      <div className="task-detail-grid">
        <div className="task-detail-editor">
          <FormField label={t('tasks.detail.titleLabel')}>
            <input value={title} maxLength={200} onChange={(event) => setTitle(event.target.value)} />
          </FormField>
          <FormField label={t('tasks.detail.notes')}>
            <textarea
              className="task-notes-input"
              value={notes}
              rows={8}
              placeholder={t('tasks.detail.notesPlaceholder')}
              onChange={(event) => setNotes(event.target.value)}
            />
          </FormField>
          <div className="task-field-row">
            <FormField label={t('tasks.detail.due')}>
              <input type="datetime-local" value={dueAt} onChange={(event) => setDueAt(event.target.value)} />
            </FormField>
            <FormField label={t('tasks.detail.remind')}>
              <input type="datetime-local" value={remindAt} onChange={(event) => setRemindAt(event.target.value)} />
            </FormField>
          </div>
          <FormField label={t('tasks.detail.executor')} hint={t('tasks.detail.executorHint')}>
            <select value={executorAgentId} onChange={(event) => setExecutorAgentId(event.target.value)}>
              <option value="">{t('tasks.detail.executorNone')}</option>
              {agents.map((agent) => (
                <option value={agent.id} key={agent.id}>{agentDisplayName(agent, t)}</option>
              ))}
            </select>
          </FormField>
          <FormField label={t('tasks.detail.instruction')} hint={t('tasks.detail.instructionHint')}>
            <textarea
              className="task-instruction-input"
              value={instruction}
              rows={4}
              onChange={(event) => setInstruction(event.target.value)}
            />
          </FormField>
          <div className="task-detail-save">
            <Button variant="primary" type="button" icon={<Save size={16} />} disabled={!dirty || saving} onClick={save}>
              {saving ? t('common.saving') : t('common.save')}
            </Button>
            {sourceConversationId && task.executor_agent_id ? (
              <Button
                variant="ghost"
                type="button"
                icon={<ExternalLink size={15} />}
                onClick={() => {
                  const agentId = agents.find((agent) => agent.id === task.executor_agent_id)?.id ?? agents[0]?.id;
                  if (agentId) onOpenConversation(agentId, sourceConversationId);
                }}
              >
                {t('tasks.detail.sourceConversation')}
              </Button>
            ) : null}
          </div>
        </div>

        <aside className="task-run-panel">
          <div className="task-run-card">
            <div className="task-run-card-heading">
              <strong>{t('tasks.detail.runTitle')}</strong>
              <small>{t('tasks.detail.runHint')}</small>
            </div>
            {activeRun ? (
              <div className="task-run-progress" role="status">
                <span className="pulse-dot" />
                {t('tasks.detail.runningWith', { name: agents.find((agent) => agent.id === activeRun.agent_id)?.name ?? activeRun.agent_id })}
                <Button
                  className="task-run-cancel"
                  variant="secondary"
                  size="sm"
                  type="button"
                  icon={<Square size={13} />}
                  disabled={saving}
                  onClick={() => void onCancelRun(activeRun)}
                >
                  {t('tasks.detail.cancelRun')}
                </Button>
              </div>
            ) : (
              <>
                <select value={runAgentId} onChange={(event) => setRunAgentId(event.target.value)} aria-label={t('tasks.detail.runAgent')}>
                  <option value="">{t('tasks.detail.executorNone')}</option>
                  {agents.map((agent) => (
                    <option value={agent.id} key={agent.id}>{agentDisplayName(agent, t)}</option>
                  ))}
                </select>
                <Button
                  variant="primary"
                  type="button"
                  icon={<Play size={16} />}
                  disabled={running || task.status === 'done'}
                  onClick={() => void onRun(runAgentId || undefined)}
                >
                  {task.status === 'done' ? t('tasks.detail.reopenToRun') : t('tasks.detail.run')}
                </Button>
              </>
            )}
          </div>
          <div className="task-runs">
            <div className="task-runs-heading">
              <strong>{t('tasks.detail.runs')}</strong>
              {runsLoading ? <span className="task-muted">{t('sidebar.loading')}</span> : null}
            </div>
            {runs.length === 0 ? (
              <p className="task-muted">{t('tasks.detail.noRuns')}</p>
            ) : runs.map((run) => (
              <article className="task-run-item" key={run.id}>
                <header>
                  <span className={`task-run-status task-run-status-${run.status}`}>{t(`tasks.runStatus.${run.status}`, undefined, run.status)}</span>
                  <span>{agents.find((agent) => agent.id === run.agent_id)?.name ?? run.agent_id}</span>
                  <time>{formatDateTime(run.started_at, locale)}</time>
                </header>
                {run.error ? <p className="task-run-error"><AlertCircle size={14} />{run.error}</p> : null}
                {run.output_preview ? <p className="task-run-output">{run.output_preview}</p> : null}
                <Button
                  variant="ghost"
                  size="sm"
                  type="button"
                  icon={<ExternalLink size={14} />}
                  onClick={() => onOpenConversation(run.agent_id, run.conversation_id)}
                >
                  {t('tasks.detail.openRun')}
                </Button>
              </article>
            ))}
          </div>
        </aside>
      </div>
    </section>
  );
}
