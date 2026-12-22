import { useCallback, useEffect, useId, useRef, useState } from 'react';
import { Bell, CalendarClock, Check, LoaderCircle, MessageSquare } from 'lucide-react';
import type { AssistantTaskSettings, ChatChannel } from '../../types';
import { listChannels, readTaskSettings, updateTaskSettings } from '../../api';
import { useI18n } from '../../i18n';
import { Button, Toggle, useFeedback } from '../../components/ui';
import { CHANNEL_TYPES } from '../settings/channelTypes';

type TaskSettingsValues = {
  daily_digest_enabled: boolean;
  daily_digest_time: string;
  reminder_channel_ids: string[];
};

const TIME_PATTERN = /^([01]\d|2[0-3]):[0-5]\d$/;

function editable(settings: AssistantTaskSettings): TaskSettingsValues {
  return {
    daily_digest_enabled: settings.daily_digest_enabled,
    daily_digest_time: settings.daily_digest_time,
    reminder_channel_ids: settings.reminder_channel_ids,
  };
}

function timeValid(value: TaskSettingsValues) {
  return !value.daily_digest_enabled || TIME_PATTERN.test(value.daily_digest_time);
}

function channelAvailable(channel: ChatChannel) {
  return channel.enabled && channel.connected && channel.binding_valid;
}

function channelIcon(channel: ChatChannel) {
  return CHANNEL_TYPES.find((type) => type.kind === channel.kind)?.iconSrc;
}

type TaskSettingsProps = {
  onManageChannels?: () => void;
};

export function TaskSettings({ onManageChannels }: TaskSettingsProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [value, setValue] = useState<TaskSettingsValues | null>(null);
  const [channels, setChannels] = useState<ChatChannel[]>([]);
  const [error, setError] = useState('');
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const alive = useRef(true);
  const savingRef = useRef(false);
  const queued = useRef<TaskSettingsValues | null>(null);
  const lastValidTime = useRef('21:30');
  const loadVersion = useRef(0);
  const reminderTitleId = useId();
  const digestTitleId = useId();
  const timeId = useId();
  const timeErrorId = useId();

  const load = useCallback(async () => {
    const version = ++loadVersion.current;
    setLoading(true);
    try {
      const [settings, loadedChannels] = await Promise.all([readTaskSettings(), listChannels()]);
      if (alive.current && version === loadVersion.current) {
        const channelIds = new Set(loadedChannels.map((channel) => channel.id));
        lastValidTime.current = settings.daily_digest_time;
        setChannels(loadedChannels);
        setValue({
          ...editable(settings),
          reminder_channel_ids: settings.reminder_channel_ids.filter((id) => channelIds.has(id)),
        });
        setError('');
      }
    } catch (cause) {
      if (alive.current && version === loadVersion.current) {
        setError(cause instanceof Error ? cause.message : t('tasks.loadFailed'));
      }
    } finally {
      if (alive.current && version === loadVersion.current) setLoading(false);
    }
  }, [t]);

  useEffect(() => {
    alive.current = true;
    void load();
    return () => {
      alive.current = false;
      loadVersion.current += 1;
    };
  }, [load]);

  async function persist(draft: TaskSettingsValues) {
    if (savingRef.current) {
      queued.current = draft;
      return;
    }
    savingRef.current = true;
    setSaving(true);
    setError('');
    try {
      const next = await updateTaskSettings({
        daily_digest_enabled: draft.daily_digest_enabled,
        daily_digest_time: draft.daily_digest_time || lastValidTime.current,
        reminder_channel_ids: draft.reminder_channel_ids,
      });
      if (!alive.current) return;
      lastValidTime.current = next.daily_digest_time;
      if (!queued.current) {
        setValue(editable(next));
        toast.success(t('tasks.settings.saved'));
      }
    } catch (cause) {
      if (alive.current) {
        setError(cause instanceof Error ? cause.message : t('tasks.settings.saveFailed'));
      }
    } finally {
      savingRef.current = false;
      if (alive.current) setSaving(false);
      const pending = queued.current;
      queued.current = null;
      if (pending && alive.current && timeValid(pending)) void persist(pending);
    }
  }

  function commit(next: TaskSettingsValues) {
    setValue(next);
    if (timeValid(next)) void persist(next);
  }

  function toggleReminderChannel(channelId: string, checked: boolean) {
    if (!value || !value.daily_digest_enabled) return;
    const selected = checked
      ? [...value.reminder_channel_ids, channelId]
      : value.reminder_channel_ids.filter((id) => id !== channelId);
    commit({ ...value, reminder_channel_ids: [...new Set(selected)] });
  }

  if (!value) {
    return (
      <div className="task-settings-body">
        {loading ? (
          <div className="task-settings-loading" role="status">
            <LoaderCircle size={18} className="is-spinning" aria-hidden="true" />
            <span>{t('sidebar.loading')}</span>
          </div>
        ) : (
          <div className="page-recovery" role="alert">
            <span>{error}</span>
            <Button onClick={() => void load()}>{t('common.retry')}</Button>
          </div>
        )}
      </div>
    );
  }

  const valid = timeValid(value);
  const selectedCount = value.reminder_channel_ids.length;

  return (
    <form
      className="task-settings-form"
      aria-label={t('tasks.settings.title')}
      aria-busy={saving}
      onSubmit={(event) => event.preventDefault()}
    >
      <div className="task-settings-body">
        {error ? (
          <div className="page-recovery" role="alert">
            <span>{error}</span>
            {valid ? <Button disabled={saving} onClick={() => void persist(value)}>{t('common.retry')}</Button> : null}
          </div>
        ) : null}
        <fieldset className="editor-fieldset task-settings-cards">
          <section className="task-settings-card" aria-labelledby={digestTitleId}>
            <div className="task-settings-card-heading">
              <h3 id={digestTitleId} className="task-settings-card-title">
                <CalendarClock size={15} aria-hidden="true" />
                <span>{t('tasks.settings.digest')}</span>
              </h3>
              <Toggle
                label={t('tasks.settings.digest')}
                checked={value.daily_digest_enabled}
                onChange={(checked) => commit({ ...value, daily_digest_enabled: checked })}
              />
            </div>
            <div className={`task-digest-time${value.daily_digest_enabled ? '' : ' is-disabled'}`}>
              <label htmlFor={timeId}>{t('tasks.settings.digestTime')}</label>
              <input
                id={timeId}
                type="time"
                value={value.daily_digest_time}
                disabled={!value.daily_digest_enabled}
                required={value.daily_digest_enabled}
                aria-invalid={!valid || undefined}
                aria-describedby={!valid ? timeErrorId : undefined}
                onChange={(event) => commit({ ...value, daily_digest_time: event.target.value })}
              />
            </div>
            {!valid ? (
              <p id={timeErrorId} className="error-text" role="alert">
                {t('tasks.settings.timeRequired')}
              </p>
            ) : null}
          </section>
          <section
            className={`task-settings-card${value.daily_digest_enabled || !channels.length ? '' : ' is-disabled'}`}
            aria-labelledby={reminderTitleId}
            aria-disabled={(!value.daily_digest_enabled && channels.length > 0) || undefined}
          >
            <div className="task-settings-card-heading">
              <h3 id={reminderTitleId} className="task-settings-card-title">
                <Bell size={15} aria-hidden="true" />
                <span>{t('tasks.settings.reminders')}</span>
              </h3>
              <span className={`task-settings-count${selectedCount ? ' is-active' : ''}`}>
                {selectedCount
                  ? t('tasks.settings.selectedChannels', { count: selectedCount })
                  : t('tasks.settings.remindersOff')}
              </span>
            </div>
            {channels.length === 0 ? (
              <div className="task-channel-empty">
                <span>{t('tasks.settings.noChannels')}</span>
                {onManageChannels ? (
                  <Button size="sm" variant="secondary" onClick={onManageChannels}>
                    {t('tasks.settings.manageChannels')}
                  </Button>
                ) : null}
              </div>
            ) : (
              <div className="task-channel-options" role="group" aria-labelledby={reminderTitleId}>
                {channels.map((channel) => {
                  const selected = value.reminder_channel_ids.includes(channel.id);
                  const available = channelAvailable(channel);
                  const statusText = available
                    ? ''
                    : t(`channels.states.${channel.status}`, undefined, channel.status);
                  const icon = channelIcon(channel);
                  return (
                    <label
                      className={`task-channel-option${selected ? ' is-selected' : ''}${available ? '' : ' is-unavailable'}`}
                      key={channel.id}
                      title={statusText ? `${channel.name} · ${statusText}` : channel.name}
                    >
                      <input
                        type="checkbox"
                        aria-label={channel.name}
                        checked={selected}
                        disabled={!value.daily_digest_enabled}
                        onChange={(event) => toggleReminderChannel(channel.id, event.target.checked)}
                      />
                      <span className="task-channel-check" aria-hidden="true">
                        <Check size={13} strokeWidth={3} />
                      </span>
                      <span className="task-channel-option-icon" aria-hidden="true">
                        {icon ? <img src={icon} alt="" /> : <MessageSquare size={16} />}
                      </span>
                      <span className="task-channel-option-copy">
                        <span className="task-channel-option-name">{channel.name}</span>
                        {statusText ? <span className="task-channel-option-status">{statusText}</span> : null}
                      </span>
                    </label>
                  );
                })}
              </div>
            )}
          </section>
        </fieldset>
      </div>
    </form>
  );
}
