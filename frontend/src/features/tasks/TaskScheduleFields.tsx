import { useEffect, useState } from 'react';
import { listChannels, listConversations } from '../../api';
import { Button, FormField } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { ChatChannel, Conversation, TaskRule, TaskSchedule } from '../../types';
import { ScheduleTimeFields } from '../scheduling/ScheduleTimeFields';
import { formatTaskTime, fromLocalInput, toLocalInput } from './taskPresentation';

type Props = {
  plan: TaskSchedule | null;
  executor: string;
  disabled: boolean;
  onChange: (plan: TaskSchedule | null) => void;
};

function defaultRule(kind: string): TaskRule {
  if (kind === 'once') return { kind, at: new Date(Math.ceil((Date.now() + 3600000) / 60000) * 60000).toISOString() };
  if (kind === 'interval') return { kind, seconds: 600 };
  const offset = -new Date().getTimezoneOffset();
  const pad = (n: number) => String(n).padStart(2, '0');
  const timezone = (offset < 0 ? '-' : '+') + pad(Math.floor(Math.abs(offset) / 60)) + ':' + pad(Math.abs(offset) % 60);
  return { kind: 'cron', expression: '0 9 * * *', timezone };
}

export function TaskScheduleFields({ plan, disabled, onChange, invalidTime }: Omit<Props, 'executor'> & { invalidTime: boolean }) {
  const { t, locale } = useI18n();
  const rule = plan?.rule;
  function selectKind(kind: string) {
    onChange(kind ? {
      rule: defaultRule(kind),
      conversation_id: plan?.conversation_id ?? null, notify_channel_id: plan?.notify_channel_id ?? null,
    } : null);
  }
  function updateRule(next: TaskRule) {
    if (plan) onChange({ ...plan, rule: next, next_at: undefined });
  }
  return (
    <fieldset className="editor-fieldset task-timing" disabled={disabled}>
      <FormField label={t('tasks.plan.title')}>
        <select value={rule?.kind ?? ''} onChange={(event) => selectKind(event.target.value)}>
          <option value="">{t('tasks.plan.none')}</option>
          <option value="once">{t('tasks.plan.once')}</option>
          <option value="cron">{t('tasks.plan.calendar')}</option>
          <option value="interval">{t('tasks.plan.interval')}</option>
        </select>
      </FormField>
      {rule?.kind === 'once' && (
        <FormField label={t('ux.executionTime')}>
          <input type="datetime-local" required aria-invalid={invalidTime || undefined} value={toLocalInput(rule.at)} onChange={(event) => updateRule({ ...rule, at: fromLocalInput(event.target.value) ?? '' })} />
        </FormField>
      )}
      {rule?.kind === 'cron' && (
        <ScheduleTimeFields schedule={rule.expression} timezone={rule.timezone} onChange={(patch) => updateRule({
          kind: 'cron', expression: patch.schedule ?? rule.expression, timezone: patch.timezone ?? rule.timezone,
        })} />
      )}
      {rule?.kind === 'interval' && <IntervalInput seconds={rule.seconds} onChange={(seconds) => updateRule({ ...rule, seconds })} />}
      {plan?.next_at && plan.enabled !== false && rule?.kind !== 'once' && (
        <p className="task-plan-meta">{t('tasks.plan.next', { time: formatTaskTime(plan.next_at, locale) })}</p>
      )}
    </fieldset>
  );
}

export function TaskExecutionFields({ plan, executor, disabled, onChange }: Props) {
  if (!plan) return null;
  return (
    <fieldset className="editor-fieldset entity-form" disabled={disabled}>
      <ExecutionOptions key={executor} executor={executor} plan={plan} onChange={onChange} />
    </fieldset>
  );
}

function IntervalInput({ seconds, onChange }: { seconds: number; onChange: (n: number) => void }) {
  const { t } = useI18n();
  const units = { d: 86400, h: 3600, m: 60, s: 1 };
  const [factor, setFactor] = useState(() => Object.values(units).find((n) => seconds % n === 0) ?? 1);
  return (
    <FormField label={t('scheduling.interval')} htmlFor="task-interval" hint={t('scheduling.intervalHint')}>
      <div className="form-grid two-column">
        <input type="number" id="task-interval" min={Math.ceil(60 / factor)} max={2592000 / factor} value={seconds / factor || ''}
          onChange={(event) => onChange(Number(event.target.value) * factor)} />
        <select aria-label={t('ux.intervalUnit')} value={factor} onChange={(event) => {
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

function ExecutionOptions({ executor, plan, onChange }: { executor: string; plan: TaskSchedule; onChange: Props['onChange'] }) {
  const { t } = useI18n();
  const [channels, setChannels] = useState<ChatChannel[]>([]);
  const [conversations, setConversations] = useState<Conversation[]>([]);
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  useEffect(() => {
    let stale = false;
    void Promise.allSettled([listChannels(), executor ? listConversations(executor) : []]).then(([channelResult, conversationResult]) => {
      if (stale) return;
      setFailed(channelResult.status === 'rejected' || conversationResult.status === 'rejected');
      setChannels(channelResult.status === 'fulfilled' ? channelResult.value ?? [] : []);
      setConversations(conversationResult.status === 'fulfilled' ? conversationResult.value ?? [] : []);
    });
    return () => { stale = true; };
  }, [executor, attempt]);
  return <>
    <FormField label={t('tasks.plan.context')}>
      <select disabled={!executor} value={plan.conversation_id ?? ''} onChange={(e) => onChange({ ...plan, conversation_id: e.target.value || null })}>
        <option value="">{t('tasks.plan.newChat')}</option>
        {plan.conversation_id && !conversations.some((c) => c.id === plan.conversation_id) && <option disabled value={plan.conversation_id}>{plan.conversation_id}</option>}
        {conversations.map((c) => <option key={c.id} value={c.id}>{c.title || c.id}</option>)}
      </select>
    </FormField>
    <FormField label={t('tasks.plan.notify')}>
      <select value={plan.notify_channel_id ?? ''} onChange={(e) => onChange({ ...plan, notify_channel_id: e.target.value || null })}>
        <option value="">{t('scheduling.notifyOff')}</option>
        {plan.notify_channel_id && !channels.some((c) => c.id === plan.notify_channel_id) && <option disabled value={plan.notify_channel_id}>{t('scheduling.unavailableChannel')}</option>}
        {channels.map((c) => <option key={c.id} disabled={!c.connected || !c.binding_valid || !c.enabled} value={c.id}>{c.name}</option>)}
      </select>
    </FormField>
    {failed && <div role="alert" className="page-recovery">{t('tasks.loadFailed')}<Button size="sm" onClick={() => setAttempt(attempt + 1)}>{t('common.retry')}</Button></div>}
  </>;
}
