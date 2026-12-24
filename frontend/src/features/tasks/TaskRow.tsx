import { Repeat2, Bell, Bot, CalendarClock, Clock3, Check, ChevronRight, LoaderCircle, Users } from 'lucide-react';
import type { Agent, AssistantTask, ChatGroup } from '../../types';
import { useI18n } from '../../i18n';
import { IconButton } from '../../components/ui';
import { agentDisplayName } from '../../components/AgentListItem';
import { activeTaskSchedule, formatTaskTime } from './taskPresentation';

export function TaskRow({ task, agents, groups, notificationChannel, pending, onOpen, onToggle }: {
  task: AssistantTask;
  agents: Agent[];
  groups: ChatGroup[];
  notificationChannel?: string;
  pending: boolean;
  onOpen: () => void;
  onToggle: () => void;
}) {
  const { t, locale } = useI18n();
  const executorGroup = task.executor_group_id ? groups.find((group) => group.id === task.executor_group_id) : undefined;
  const executorAgent = task.executor_agent_id ? agents.find((agent) => agent.id === task.executor_agent_id) : undefined;
  const executorName = executorGroup?.name ?? (executorAgent ? agentDisplayName(executorAgent, t) : '');
  const schedule = task.status === 'done' ? task.schedule : activeTaskSchedule(task);
  const rule = schedule?.rule;
  const oneTime = rule?.kind === 'once';
  const runAt = oneTime ? rule.at : schedule?.next_at;
  const time = runAt && formatTaskTime(runAt, locale);
  const endedSeries = !oneTime && task.status === 'done';
  const channelId = notificationChannel ? 'task-channel-' + task.seq : undefined;
  const channelLabel = notificationChannel ? [t('tasks.plan.notify'), notificationChannel].join(' · ') : undefined;
  return (
    <li data-task-seq={String(task.seq)} className={`task-row${task.status === 'done' ? ' is-done' : ''}`}>
      <IconButton
        className="task-complete-button"
        variant={task.status === 'done' ? 'default' : 'ghost'}
        label={t(task.status === 'done' ? 'tasks.reopenTask' : task.schedule && task.schedule.rule.kind !== 'once' ? 'tasks.plan.completeTitle' : 'tasks.completeTask', { title: task.title })}
        aria-pressed={task.status === 'done'}
        disabled={pending}
        onClick={onToggle}
      >
        {pending ? <LoaderCircle size={17} className="is-spinning" /> : task.status === 'done' ? <Check size={17} /> : <span className="task-check-ring" />}
      </IconButton>
      <button className="task-row-open" type="button" onClick={onOpen} aria-label={t('tasks.openTask', { title: task.title })} aria-describedby={channelId}>
        <span className="task-row-copy">
          <strong className="task-row-title">{task.title}</strong>
          <span className="task-row-meta">
            <span><Clock3 size={13} aria-hidden="true" />{t('tasks.detail.createdAt', { time: formatTaskTime(task.created_at, locale) })}</span>
            <span className="task-status">{t(task.source_conversation_id ? 'tasks.detail.chatCreation' : 'tasks.detail.manualCreation')}</span>
            {schedule && (
              <span className="task-plan-meta">
                {oneTime ? <CalendarClock size={13} aria-hidden="true" /> : <Repeat2 size={13} aria-hidden="true" />}
                {t(oneTime ? 'tasks.plan.single' : 'tasks.plan.recurring')}
                {time && ' · ' + (endedSeries ? t('tasks.plan.previouslyScheduled', { time }) : time)}
              </span>
            )}
            {executorName ? <span title={executorName}>{executorGroup ? <Users size={13} aria-hidden="true" /> : <Bot size={13} aria-hidden="true" />}{executorName}</span> : null}
            {notificationChannel && (
              <span className="task-row-channel" title={channelLabel}>
                <span id={channelId} hidden>{channelLabel}</span>
                <Bell size={13} aria-hidden="true" />
                <span>{notificationChannel}</span>
              </span>
            )}
          </span>
          {task.notes ? <span className="task-row-note">{task.notes}</span> : null}
        </span>
        <span className="task-row-end" aria-hidden="true"><ChevronRight size={16} /></span>
      </button>
    </li>
  );
}
