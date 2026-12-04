import { useState } from 'react';
import { FormField } from '../../components/ui';
import { useI18n } from '../../i18n';

type SchedulePatch = { schedule?: string; timezone?: string };
type Frequency = 'daily' | 'weekdays' | 'weekly';

/** Only interpret expressions whose complete meaning is known. Preserve every other Cron unchanged. */
function simpleSchedule(schedule: string) {
  const match = schedule.match(/^(\d{1,2}) (\d{1,2}) \* \* (\*|1-5|[0-6])$/);
  if (!match || Number(match[1]) >= 60 || Number(match[2]) >= 24) return null;
  const frequency: Frequency = match[3] === '*' ? 'daily' : match[3] === '1-5' ? 'weekdays' : 'weekly';
  return { frequency, day: match[3], time: `${match[2].padStart(2, '0')}:${match[1].padStart(2, '0')}` };
}

export function ScheduleTimeFields({ schedule, timezone, onChange }: {
  schedule: string;
  timezone: string;
  onChange: (patch: SchedulePatch) => void;
}) {
  const { t } = useI18n();
  const parsed = simpleSchedule(schedule);
  const [advancedMode, setAdvancedMode] = useState(false);
  const advanced = advancedMode || !parsed;
  const time = parsed?.time ?? '09:00';

  function changeTime(value: string, days = parsed?.day ?? '*') {
    if (!/^\d{2}:\d{2}$/.test(value)) return;
    const [hour, minute] = value.split(':').map(Number);
    if (hour > 23 || minute > 59) return;
    onChange({ schedule: `${minute} ${hour} * * ${days}` });
  }

  return <>
    <FormField label={t('ux.frequency')} htmlFor="scheduling-frequency">
      <select id="scheduling-frequency" value={advanced ? 'custom' : parsed.frequency} onChange={(event) => {
        const value = event.target.value;
        setAdvancedMode(value === 'custom');
        if (value !== 'custom') changeTime(time, value === 'daily' ? '*' : value === 'weekdays' ? '1-5' : '1');
      }}>
        {['daily', 'weekdays', 'weekly', 'custom'].map((key) => (
          <option key={key} value={key}>{t(`ux.frequencyOptions.${key}`)}</option>
        ))}
      </select>
    </FormField>
    {advanced ? (
      <FormField label={t('scheduling.schedule')} htmlFor="scheduling-schedule" hint={t('scheduling.scheduleHint')}>
        <input id="scheduling-schedule" value={schedule} onChange={(event) => onChange({ schedule: event.target.value })} placeholder="0 9 * * *" />
      </FormField>
    ) : (
      <FormField label={t('ux.executionTime')} htmlFor="scheduling-time">
        <input id="scheduling-time" type="time" value={time} onChange={(event) => changeTime(event.target.value)} />
      </FormField>
    )}
    {!advanced && parsed.frequency === 'weekly' ? (
      <FormField label={t('ux.weekday')} htmlFor="scheduling-weekday">
        <select id="scheduling-weekday" value={parsed.day} onChange={(event) => changeTime(time, event.target.value)}>
          {['0', '1', '2', '3', '4', '5', '6'].map((day) => <option key={day} value={day}>{t(`ux.weekdays.${day}`)}</option>)}
        </select>
      </FormField>
    ) : null}
    <FormField label={t('scheduling.timezone')} htmlFor="scheduling-timezone" hint={t('ux.timezoneHint')}>
      <input id="scheduling-timezone" value={timezone} onChange={(event) => onChange({ timezone: event.target.value })} placeholder="+08:00" />
    </FormField>
    <p className="cron-summary">
      {advanced ? t('ux.advancedSchedule') : `${t(`ux.frequencyOptions.${parsed.frequency}`)} ${parsed.frequency === 'weekly' ? t(`ux.weekdays.${parsed.day}`) : ''} ${time}`} · UTC{timezone}
    </p>
  </>;
}

export function HeartbeatIntervalField({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const { t } = useI18n();
  const amount = value.match(/^\d+/)?.[0] ?? '';
  const unit = value.match(/[smhd]$/i)?.[0].toLowerCase() ?? 's';
  return <FormField label={t('scheduling.interval')} htmlFor="scheduling-interval" hint={t('scheduling.intervalHint')}>
    <div className="form-grid two-column">
      <input id="scheduling-interval" type="number" min={1} value={amount} onChange={(event) => onChange(`${event.target.value}${unit}`)} />
      <select aria-label={t('ux.intervalUnit')} value={unit} onChange={(event) => onChange(`${amount || '1'}${event.target.value}`)}>
        {['s', 'm', 'h', 'd'].map((key) => <option key={key} value={key}>{t(`ux.units.${key}`)}</option>)}
      </select>
    </div>
  </FormField>;
}
