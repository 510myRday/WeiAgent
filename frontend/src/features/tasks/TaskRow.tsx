import { Bell, Bot, CalendarClock, Check, ChevronRight, CircleEllipsis, LoaderCircle, Users } from 'lucide-react';
import type { Agent, AssistantTask, ChatGroup } from '../../types';
import { useI18n } from '../../i18n';
import { IconButton } from '../../components/ui';
import { agentDisplayName } from '../../components/AgentListItem';
import { formatTaskTime, isTaskOverdue } from './taskPresentation';

export function TaskRow({ task, agents, groups, pending, now, onOpen, onToggle }: {
  task: AssistantTask;
  agents: Agent[];
  groups: ChatGroup[];
  pending: boolean;
  now: number;
  onOpen: () => void;
  onToggle: () => void;
}) {
  const { t, locale } = useI18n();
  const overdue = isTaskOverdue(task, now);
  const executorGroup = task.executor_group_id ? groups.find((group) => group.id === task.executor_group_id) : undefined;
  const executorAgent = task.executor_agent_id ? agents.find((agent) => agent.id === task.executor_agent_id) : undefined;
  const executorName = executorGroup?.name ?? (executorAgent ? agentDisplayName(executorAgent, t) : '');
  const showStatus = task.status === 'doing';
  const hasMeta = showStatus || Boolean(task.due_at) || Boolean(task.remind_at && task.status !== 'done') || Boolean(executorName);
  return (
    <li data-task-seq={String(task.seq)} className={`task-row${task.status === 'done' ? ' is-done' : ''}`}>
      <IconButton
        className="task-complete-button"
        variant={task.status === 'done' ? 'default' : 'ghost'}
        label={t(task.status === 'done' ? 'tasks.reopenTask' : task.status === 'doing' ? 'tasks.reviewTask' : 'tasks.completeTask', { title: task.title })}
        aria-pressed={task.status === 'done'}
        disabled={pending}
        onClick={task.status === 'doing' ? onOpen : onToggle}
      >
        {pending ? <LoaderCircle size={17} className="is-spinning" /> : task.status === 'done' ? <Check size={17} /> : task.status === 'doing' ? <CircleEllipsis size={18} /> : <span className="task-check-ring" />}
      </IconButton>
      <button className="task-row-open" type="button" onClick={onOpen} aria-label={t('tasks.openTask', { title: task.title })}>
        <span className="task-row-copy">
          <strong className="task-row-title">{task.title}</strong>
          {hasMeta ? (
            <span className="task-row-meta">
              {showStatus ? <span className={`task-status task-status-${task.status}`}>{t(`tasks.status.${task.status}`)}</span> : null}
              {task.due_at ? <span className={overdue ? 'task-due is-overdue' : 'task-due'}><CalendarClock size={13} aria-hidden="true" />{overdue ? `${t('tasks.summary.overdue')} · ` : ''}{t('tasks.dueAt', { time: formatTaskTime(task.due_at, locale) })}</span> : null}
              {task.remind_at && task.status !== 'done' ? <span title={formatTaskTime(task.remind_at, locale)}><Bell size={13} aria-hidden="true" />{t('tasks.reminderSet', { time: formatTaskTime(task.remind_at, locale) })}</span> : null}
              {executorName ? <span title={executorName}>{executorGroup ? <Users size={13} aria-hidden="true" /> : <Bot size={13} aria-hidden="true" />}{executorName}</span> : null}
            </span>
          ) : null}
          {task.notes ? <span className="task-row-note">{task.notes}</span> : null}
        </span>
        <span className="task-row-end" aria-hidden="true"><ChevronRight size={16} /></span>
      </button>
    </li>
  );
}
