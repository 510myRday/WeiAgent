import { StatusBadge } from '../../components/ui/StatusBadge';
import { Bell, Bot, CalendarClock, Clock3, Users } from 'lucide-react';
import type { Agent, AssistantTask, ChatGroup, TaskRule } from '../../types';
import { useI18n } from '../../i18n';
import { agentDisplayName } from '../../components/AgentListItem';
import { simpleSchedule } from '../scheduling/ScheduleTimeFields';
import { activeTaskSchedule, formatTaskTime, taskKind } from './taskPresentation';

function RuleLabel({ rule }: { rule: TaskRule }) {
  const { t, locale } = useI18n();
  if (rule.kind === 'once') return <>{t('tasks.plan.once')} · {formatTaskTime(rule.at, locale)}</>;
  if (rule.kind === 'interval') {
    const [unit, factor] = Object.entries({ day: 86400, hour: 3600, minute: 60, second: 1 } as const)
      .find(([, n]) => rule.seconds % n === 0)!;
    const value = new Intl.NumberFormat(locale, { style: 'unit', unit, unitDisplay: 'long' }).format(rule.seconds / factor);
    return <>{t('tasks.every', { value })}</>;
  }
  const parsed = simpleSchedule(rule.expression);
  const label = !parsed ? rule.expression : parsed.frequency === 'monthly'
    ? t('ux.monthlySummary', { time: parsed.time, days: parsed.monthDays.join(locale === 'zh' ? '、' : ', ') })
    : [t(`ux.frequencyOptions.${parsed.frequency}`), parsed.frequency === 'weekly' && t(`ux.weekdays.${parsed.weekday}`), parsed.time].filter(Boolean).join(' ');
  return <span title={label + ' · UTC' + rule.timezone}>{label} · UTC{rule.timezone}</span>;
}

export function TaskRow({ task, agents, groups, notificationChannel, onOpen }: {
  task: AssistantTask;
  agents: Agent[];
  groups: ChatGroup[];
  notificationChannel?: string;
  onOpen: () => void;
}) {
  const { t, locale } = useI18n();
  const kind = taskKind(task);
  const ended = kind === 'scheduled' && task.status === 'done';
  const active = activeTaskSchedule(task);
  const run = task.last_run;
  const oneTimeSuccess = task.schedule?.rule.kind === 'once' && run?.status === 'completed';
  const showRunStatus = kind === 'manual' || run?.status === 'running' || run?.status === 'failed'
    || (ended && !oneTimeSuccess);
  const group = task.executor_group_id && groups.find((item) => item.id === task.executor_group_id);
  const agent = task.executor_agent_id && agents.find((item) => item.id === task.executor_agent_id);
  const executorName = group ? group.name : agent ? agentDisplayName(agent, t) : '';
  const channelId = notificationChannel ? 'task-channel-' + task.seq : undefined;
  const channelLabel = notificationChannel ? [t('tasks.plan.notify'), notificationChannel].join(' · ') : undefined;
  const canRun = Boolean(task.executor_agent_id || task.executor_group_id);
  return (
    <li data-task-seq={task.seq} className={'task-row is-' + kind}>
      <button className="task-row-open" type="button" onClick={onOpen} aria-label={t('tasks.openTask', { title: task.title })} aria-describedby={channelId}>
        <span className="task-row-copy">
          <strong className="task-row-title">{task.title}</strong>
          <span className="task-row-meta">
            {task.schedule && <span className="task-plan-meta"><CalendarClock size={13} /><RuleLabel rule={task.schedule.rule} /></span>}
            {executorName ? <span title={executorName}>{group ? <Users size={13} /> : <Bot size={13} />}{executorName}</span> :
              !canRun && <span className="task-field-warning">{t('tasks.noExecutor')}</span>}
            {notificationChannel && <span className="task-row-channel" title={channelLabel}>
              <span id={channelId} hidden>{channelLabel}</span>
              <Bell size={13} /><span>{notificationChannel}</span>
            </span>}
            {kind === 'manual' && !run && <span>{t('tasks.never')}</span>}
            {run && (
              <span><Clock3 size={13} />{t('tasks.latest', { time: formatTaskTime(run.started_at, locale) })}</span>
            )}
            {run && showRunStatus && (
              <StatusBadge className="task-status" status={run.status}>{run.status === 'completed' ? t('tasks.success') : t(`tasks.runStatus.${run.status}`, undefined, run.status)}</StatusBadge>
            )}
          </span>
          {kind === 'scheduled' && (active?.next_at && active.rule.kind !== 'once'
            ? <span className="task-next-run">{t('tasks.plan.next', { time: formatTaskTime(active.next_at, locale, active.rule.kind === 'interval') })}</span>
            : !active && <span className="task-row-meta">{t(ended ? 'tasks.ended' : 'tasks.paused')}</span>)}
          {task.notes && kind !== 'scheduled' ? <span className="task-row-note">{task.notes}</span> : null}
        </span>
      </button>
    </li>
  );
}
