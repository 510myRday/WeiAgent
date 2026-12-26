import { useCallback, useEffect, useId, useState } from 'react';
import { AlarmClock, CalendarDays, Timer } from 'lucide-react';
import { listChannels, listConversations } from '../../api';
import { Button, FormField, PaneHeader } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { TaskRule } from '../../types';
import { channelName, feishuNotificationTarget } from '../settings/channelTypes';
import { ScheduleTimeFields } from '../scheduling/ScheduleTimeFields';
import { defaultRule, formatTaskTime, fromLocalInput, toLocalInput, type EditableSchedule } from './taskPresentation';

type ScheduleProps = {
  plan: EditableSchedule;
  disabled: boolean;
  onChange: (plan: EditableSchedule) => void;
};

const scheduleOptions = [
  { kind: 'once', label: 'tasks.plan.once', icon: AlarmClock },
  { kind: 'cron', label: 'tasks.plan.calendar', icon: CalendarDays },
  { kind: 'interval', label: 'tasks.plan.interval', icon: Timer },
] as const;

export function TaskScheduleFields({ plan, disabled, onChange, invalidTime }: ScheduleProps & { invalidTime: boolean }) {
  const { t, locale } = useI18n();
  const groupId = useId();
  const rule = plan.rule;
  const nextRun = plan.next_at && plan.enabled !== false
    ? t('tasks.plan.next', { time: formatTaskTime(plan.next_at, locale) }) : null;
  function selectKind(kind: TaskRule['kind']) {
    const next = defaultRule(kind);
    onChange({
      rule: next,
      intervalAt: next.kind === 'interval'
        ? new Date(Math.ceil((Date.now() + next.seconds * 1000) / 60000) * 60000).toISOString() : undefined,
      conversation_id: plan.conversation_id, notify_channel_id: plan.notify_channel_id,
    });
  }
  function updateRule(next: TaskRule) {
    onChange({ ...plan, rule: next, next_at: undefined });
  }
  return (
    <fieldset className="editor-fieldset task-timing task-editor-section" disabled={disabled}>
      <PaneHeader variant="section" title={<>{t('tasks.plan.title')} <span className="required-marker" aria-hidden="true">*</span></>} />
      <div className="task-schedule-options" role="radiogroup" aria-label={t('tasks.plan.title')}>
        {scheduleOptions.map(({ kind, label, icon: Icon }) => (
          <label className="task-schedule-option" key={kind}>
            <Icon size={19} aria-hidden="true" />
            {t(label)}
            <input type="radio" name={groupId} value={kind}
              checked={rule.kind === kind} onChange={() => selectKind(kind)} />
          </label>
        ))}
      </div>
      <div className="task-rule-fields">
        {rule.kind === 'once' && (
          <FormField label={t('ux.executionTime')} required>
            <input type="datetime-local" required aria-invalid={invalidTime || undefined} value={toLocalInput(rule.at)} onChange={(event) => updateRule({ ...rule, at: fromLocalInput(event.target.value) ?? '' })} />
          </FormField>
        )}
        {rule.kind === 'cron' && (
          <ScheduleTimeFields schedule={rule.expression} timezone={rule.timezone} showSummary={false}
            frequencyHint={nextRun && <span className="task-next-run">{nextRun}</span>}
            onChange={(patch) => updateRule({
              kind: 'cron', expression: patch.schedule ?? rule.expression, timezone: patch.timezone ?? rule.timezone,
            })} />
        )}
        {rule.kind === 'interval' && <>
          <FormField className="task-interval-start" label={t('tasks.plan.nextTime')} required>
            <input type="datetime-local" required step={1} aria-invalid={invalidTime || undefined}
              value={toLocalInput(plan.intervalAt ?? plan.next_at ?? null, true)}
              onChange={event => onChange({ ...plan, intervalAt: fromLocalInput(event.target.value) ?? '' })} />
          </FormField>
          <IntervalInput seconds={rule.seconds} onChange={seconds => onChange({
            ...plan, rule: { ...rule, seconds },
            intervalAt: plan.intervalAt ?? plan.next_at ?? undefined,
          })} />
        </>}
      </div>
    </fieldset>
  );
}

function IntervalInput({ seconds, onChange }: { seconds: number; onChange: (n: number) => void }) {
  const { t } = useI18n();
  const units = { d: 86400, h: 3600, m: 60, s: 1 };
  const [factor, setFactor] = useState(() => Object.values(units).find((n) => seconds % n === 0) ?? 1);
  return (
    <FormField className="task-interval-field" required label={t('scheduling.interval')} htmlFor="task-interval"
      hint={t('tasks.plan.intervalHint')}>
      <div className="task-interval-controls">
        <input type="number" id="task-interval" min={Math.ceil(60 / factor)} max={2592000 / factor} value={seconds / factor || ''}
          onChange={(event) => onChange(Number(event.target.value) * factor)} />
        <select required aria-label={t('ux.intervalUnit')} value={factor} onChange={(event) => {
          const n = Number(event.target.value);
          setFactor(n);
          onChange(seconds / factor * n);
        }}>
          {Object.entries(units).map(([unit, n]) => <option key={unit} value={n}>{t(`ux.units.${unit}`)}</option>)}
        </select>
      </div>
    </FormField>
  );
}

function useTaskOptions<T>(load: () => Promise<T[]>) {
  const { t } = useI18n();
  const [options, setOptions] = useState<T[]>([]);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let stale = false;
    void load().then((items) => {
      if (stale) return;
      setOptions(items);
      setFailed(false);
    }, () => {
      if (!stale) setFailed(true);
    });
    return () => { stale = true; };
  }, [load, attempt]);
  const retry = failed && <div role="alert" className="page-recovery">
    {t('tasks.loadFailed')}<Button size="sm" onClick={() => setAttempt(attempt + 1)}>{t('common.retry')}</Button>
  </div>;
  return { options, retry };
}

export function TaskConversationField({ executor, value, disabled, onChange }: {
  executor: string;
  value: string | null;
  disabled: boolean;
  onChange: (id: string | null) => void;
}) {
  const { t } = useI18n();
  const load = useCallback(() => executor ? listConversations(executor) : Promise.resolve([]), [executor]);
  const { options: conversations, retry } = useTaskOptions(load);
  return <>
    <FormField label={t('tasks.plan.context')}>
      <select disabled={disabled || !executor} value={value ?? ''} onChange={(e) => onChange(e.target.value || null)}>
        <option value="">{t('tasks.plan.newChat')}</option>
        {value && !conversations.some((c) => c.id === value) && <option disabled value={value}>{value}</option>}
        {conversations.map((c) => <option key={c.id} value={c.id}>{c.title || c.id}</option>)}
      </select>
    </FormField>
    {retry}
  </>;
}

export function TaskNotificationField({ value, disabled, onChange }: {
  value: string | null;
  disabled: boolean;
  onChange: (id: string | null) => void;
}) {
  const { t } = useI18n();
  const { options: channels, retry } = useTaskOptions(listChannels);
  const feishu = channels.find((c) => c.id === value)?.feishu_options;
  const hint = feishu ? t('channels.access.notice', { target: feishuNotificationTarget(feishu, t) }) : undefined;
  return <>
    <FormField label={t('tasks.plan.notify')} hint={hint}>
      <select disabled={disabled} value={value ?? ''} onChange={(e) => onChange(e.target.value || null)}>
        <option value="">{t('scheduling.notifyOff')}</option>
        {value && !channels.some((c) => c.id === value) && <option disabled value={value}>{t('scheduling.unavailableChannel')}</option>}
        {channels.map((c) => <option key={c.id} disabled={!c.connected || !c.binding_valid || !c.enabled || c.notifications_enabled === false} value={c.id}>{channelName(c, t)}</option>)}
      </select>
    </FormField>
    {retry}
  </>;
}
