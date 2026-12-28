import { useState, type ReactNode } from 'react';
import { Button, FormField } from '../../components/ui';
import { useI18n } from '../../i18n';
import '../../styles/schedule-time.css';

type SchedulePatch = { schedule?: string; timezone?: string };
type Frequency = 'daily' | 'weekdays' | 'weekly' | 'monthly';
const MONTH_DAYS = Array.from({ length: 31 }, (_, index) => index + 1);

/** Only interpret expressions whose complete meaning is known. Preserve every other Cron unchanged. */
export function simpleSchedule(schedule: string) {
  const match = schedule.match(/^(\d{1,2}) (\d{1,2}) (\*|\d{1,2}(?:,\d{1,2})*) \* (\*|1-5|[0-6])$/);
  if (!match || Number(match[1]) >= 60 || Number(match[2]) >= 24) return null;
  const [, minute, hour, dates, weekday] = match;
  const time = `${hour.padStart(2, '0')}:${minute.padStart(2, '0')}`;
  const monthDays = dates === '*' ? [] : [...new Set(dates.split(',').map(Number))].sort((a, b) => a - b);
  if (monthDays.length && (weekday !== '*' || monthDays.some((day) => day < 1 || day > 31))) return null;
  const frequency: Frequency = monthDays.length ? 'monthly' : weekday === '*' ? 'daily' : weekday === '1-5' ? 'weekdays' : 'weekly';
  return { frequency, monthDays, weekday, time };
}

export function ScheduleTimeFields({ schedule, timezone, frequencyHint, showSummary = true, onChange }: {
  schedule: string;
  timezone: string;
  frequencyHint?: ReactNode;
  showSummary?: boolean;
  onChange: (patch: SchedulePatch) => void;
}) {
  const { t, locale } = useI18n();
  const parsed = simpleSchedule(schedule);
  const [advancedMode, setAdvancedMode] = useState(false);
  const advanced = advancedMode || !parsed;
  const time = parsed?.time ?? '09:00';

  function changeTime(value: string, monthDays = parsed?.monthDays ?? [], weekday = parsed?.weekday ?? '*') {
    if (!/^\d{2}:\d{2}$/.test(value)) return;
    const [hour, minute] = value.split(':').map(Number);
    if (hour > 23 || minute > 59) return;
    onChange({ schedule: `${minute} ${hour} ${monthDays.join(',') || '*'} * ${weekday}` });
  }

  function changeFrequency(value: string) {
    setAdvancedMode(value === 'custom');
    if (value === 'custom' || value === parsed?.frequency) return;
    const weekday = value === 'weekly' ? '1' : value === 'weekdays' ? '1-5' : '*';
    changeTime(time, value === 'monthly' ? [1] : [], weekday);
  }

  function summary() {
    if (advanced) return t('ux.advancedSchedule');
    if (parsed.frequency === 'monthly') {
      return t('ux.monthlySummary', { days: parsed.monthDays.join(locale === 'zh' ? '、' : ', '), time });
    }
    const weekday = parsed.frequency === 'weekly' ? t(`ux.weekdays.${parsed.weekday}`) : '';
    return [t(`ux.frequencyOptions.${parsed.frequency}`), weekday, time].filter(Boolean).join(' ');
  }

  return <>
    <FormField required label={t('ux.frequency')} htmlFor="scheduling-frequency" hint={frequencyHint}>
      <select id="scheduling-frequency" value={advanced ? 'custom' : parsed.frequency} onChange={(event) => changeFrequency(event.target.value)}>
        {['daily', 'weekdays', 'weekly', 'monthly', 'custom'].map((key) => (
          <option key={key} value={key}>{t(`ux.frequencyOptions.${key}`)}</option>
        ))}
      </select>
    </FormField>
    {advanced ? (
      <FormField required label={t('scheduling.schedule')} htmlFor="scheduling-schedule" hint={t('scheduling.scheduleHint')}>
        <input id="scheduling-schedule" value={schedule} onChange={(event) => onChange({ schedule: event.target.value })} placeholder="0 9 * * *" />
      </FormField>
    ) : (
      <FormField required label={t('ux.executionTime')} htmlFor="scheduling-time">
        <input id="scheduling-time" type="time" value={time} onChange={(event) => changeTime(event.target.value)} />
      </FormField>
    )}
    {!advanced && parsed.frequency === 'weekly' ? (
      <FormField required label={t('ux.weekday')} htmlFor="scheduling-weekday">
        <select id="scheduling-weekday" value={parsed.weekday} onChange={(event) => changeTime(time, [], event.target.value)}>
          {['0', '1', '2', '3', '4', '5', '6'].map((day) => <option key={day} value={day}>{t(`ux.weekdays.${day}`)}</option>)}
        </select>
      </FormField>
    ) : null}
    {!advanced && parsed.frequency === 'monthly' ? (
      <fieldset className="form-field scheduling-month-days" aria-describedby="scheduling-month-days-hint">
        <legend className="form-field-heading">
          <span>{t('ux.monthDays')}<span className="required-marker" aria-hidden="true">*</span></span>
        </legend>
        <div className="scheduling-day-grid">
          {MONTH_DAYS.map((day) => {
            const selected = parsed.monthDays.includes(day);
            const lastSelected = selected && parsed.monthDays.length === 1;
            return <Button key={day} size="sm" variant={selected ? 'primary' : 'secondary'}
              aria-pressed={selected} aria-disabled={lastSelected}
              onClick={() => {
                if (lastSelected) return;
                const days = selected ? parsed.monthDays.filter((d) => d !== day) : [...parsed.monthDays, day].sort((a, b) => a - b);
                changeTime(time, days);
              }}>
              {day}
            </Button>;
          })}
        </div>
        <p className="form-field-hint" id="scheduling-month-days-hint">{t('ux.monthDaysHint')}</p>
      </fieldset>
    ) : null}
    <FormField required label={t('scheduling.timezone')} htmlFor="scheduling-timezone" hint={t('ux.timezoneHint')}>
      <input id="scheduling-timezone" value={timezone} onChange={(event) => onChange({ timezone: event.target.value })} placeholder="+08:00" />
    </FormField>
    {showSummary && <p className="cron-summary">{summary()} · UTC{timezone}</p>}
  </>;
}

export function HeartbeatIntervalField({ value, onChange }: { value: string; onChange: (value: string) => void }) {
  const { t } = useI18n();
  const amount = value.match(/^\d+/)?.[0] ?? '';
  const unit = value.match(/[smhd]$/i)?.[0].toLowerCase() ?? 's';
  return <FormField required label={t('scheduling.interval')} htmlFor="scheduling-interval" hint={t('scheduling.intervalHint')}>
    <div className="form-grid two-column">
      <input id="scheduling-interval" type="number" min={1} value={amount} onChange={(event) => onChange(`${event.target.value}${unit}`)} />
      <select required aria-label={t('ux.intervalUnit')} value={unit} onChange={(event) => onChange(`${amount || '1'}${event.target.value}`)}>
        {['s', 'm', 'h', 'd'].map((key) => <option key={key} value={key}>{t(`ux.units.${key}`)}</option>)}
      </select>
    </div>
  </FormField>;
}
