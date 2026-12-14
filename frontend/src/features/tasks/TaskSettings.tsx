import { useEffect, useState } from 'react';
import { ArrowLeft, BellRing, CalendarClock, Save } from 'lucide-react';

import type { Agent, AssistantTaskSettings, UpdateTaskSettingsPayload } from '../../types';
import { useI18n } from '../../i18n';
import { Button, FormField } from '../../components/ui';
import { agentDisplayName } from '../../components/AgentListItem';

interface TaskSettingsProps {
  settings: AssistantTaskSettings;
  agents: Agent[];
  saving: boolean;
  error: string;
  onSave: (payload: UpdateTaskSettingsPayload) => Promise<void>;
  onBack: () => void;
}

export function TaskSettings({ settings, agents, saving, error, onSave, onBack }: TaskSettingsProps) {
  const { t } = useI18n();
  const [reminders, setReminders] = useState(settings.reminders_enabled);
  const [digest, setDigest] = useState(settings.daily_digest_enabled);
  const [digestTime, setDigestTime] = useState(settings.daily_digest_time);
  const [executor, setExecutor] = useState(settings.default_executor_agent_id ?? '');

  useEffect(() => {
    setReminders(settings.reminders_enabled);
    setDigest(settings.daily_digest_enabled);
    setDigestTime(settings.daily_digest_time);
    setExecutor(settings.default_executor_agent_id ?? '');
  }, [settings]);

  function save() {
    void onSave({
      reminders_enabled: reminders,
      daily_digest_enabled: digest,
      daily_digest_time: digestTime,
      default_executor_agent_id: executor || null,
    });
  }

  return (
    <section className="task-settings" aria-label={t('tasks.settings.title')}>
      <header className="task-detail-header">
        <Button className="main-back-button" variant="ghost" type="button" onClick={onBack} icon={<ArrowLeft size={17} />}>
          {t('common.back')}
        </Button>
        <div className="task-detail-heading">
          <h2>{t('tasks.settings.title')}</h2>
          <p>{t('tasks.settings.description')}</p>
        </div>
        <Button variant="primary" type="button" icon={<Save size={16} />} disabled={saving} onClick={save}>
          {saving ? t('common.saving') : t('common.save')}
        </Button>
      </header>
      {error ? <div className="page-recovery" role="alert"><span>{error}</span></div> : null}
      <div className="task-settings-grid">
        <article className="task-setting-card">
          <div className="task-setting-card-heading">
            <BellRing size={18} />
            <div>
              <strong>{t('tasks.settings.reminders')}</strong>
              <small>{t('tasks.settings.remindersHint')}</small>
            </div>
            <label className="toggle-switch" title={t('tasks.settings.reminders')} aria-label={t('tasks.settings.reminders')}>
              <input type="checkbox" checked={reminders} onChange={(event) => setReminders(event.target.checked)} />
              <span className="toggle-slider" />
            </label>
          </div>
        </article>
        <article className="task-setting-card">
          <div className="task-setting-card-heading">
            <CalendarClock size={18} />
            <div>
              <strong>{t('tasks.settings.digest')}</strong>
              <small>{t('tasks.settings.digestHint')}</small>
            </div>
            <label className="toggle-switch" title={t('tasks.settings.digest')} aria-label={t('tasks.settings.digest')}>
              <input type="checkbox" checked={digest} onChange={(event) => setDigest(event.target.checked)} />
              <span className="toggle-slider" />
            </label>
          </div>
          <FormField label={t('tasks.settings.digestTime')}>
            <input type="time" value={digestTime} disabled={!digest} onChange={(event) => setDigestTime(event.target.value)} />
          </FormField>
        </article>
        <article className="task-setting-card">
          <div className="task-setting-card-heading">
            <div>
              <strong>{t('tasks.settings.defaultExecutor')}</strong>
              <small>{t('tasks.settings.defaultExecutorHint')}</small>
            </div>
          </div>
          <FormField label={t('tasks.settings.defaultExecutor')}>
            <select value={executor} onChange={(event) => setExecutor(event.target.value)}>
              <option value="">{t('tasks.settings.executorNone')}</option>
              {agents.map((agent) => (
                <option value={agent.id} key={agent.id}>{agentDisplayName(agent, t)}</option>
              ))}
            </select>
          </FormField>
        </article>
      </div>
    </section>
  );
}
