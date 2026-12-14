import { useEffect, useState } from 'react';
import { ArrowLeft, RefreshCw } from 'lucide-react';

import type { AgentToolsConfig, AgentToolsSettings } from '../../toolTypes';
import {
  readAgentToolsConfig,
  readToolDefaults,
  updateAgentToolsConfig,
  updateToolDefaults,
} from '../../api';
import { useI18n } from '../../i18n';
import { AutoSaveIndicator, Button, IconButton, InheritToggle } from '../../components/ui';

interface TaskMemoryToolSettingsProps {
  scope: 'defaults' | 'agent';
  agentId?: string;
  onBack?: () => void;
}

export function TaskMemoryToolSettings({ scope, agentId, onBack }: TaskMemoryToolSettingsProps) {
  const { t } = useI18n();
  const [config, setConfig] = useState<AgentToolsConfig | null>(null);
  const [settings, setSettings] = useState<AgentToolsSettings | null>(null);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState('');
  const [loadAttempt, setLoadAttempt] = useState(0);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError('');
    const request = scope === 'defaults'
      ? readToolDefaults().then((value) => { if (!cancelled) setConfig(value); })
      : agentId
        ? readAgentToolsConfig(agentId).then((value) => { if (!cancelled) setSettings(value); })
        : Promise.reject(new Error(t('tools.taskMemory.agentRequired')));
    request.catch((requestError: unknown) => {
      if (!cancelled) setError(requestError instanceof Error ? requestError.message : t('tools.taskMemory.loadFailed'));
    }).finally(() => {
      if (!cancelled) setLoading(false);
    });
    return () => { cancelled = true; };
  }, [agentId, loadAttempt, scope, t]);

  const enabled = scope === 'defaults'
    ? config?.task_memory?.enabled ?? true
    : settings?.effective.task_memory?.enabled ?? true;
  const inherited = scope === 'agent' && settings?.overrides.task_memory?.enabled === undefined;

  async function persist(nextEnabled: boolean, makeInherited = false) {
    if (saving) return;
    setSaving(true);
    setError('');
    try {
      if (scope === 'defaults' && config) {
        const saved = await updateToolDefaults({ ...config, task_memory: { enabled: nextEnabled } });
        setConfig(saved);
      } else if (agentId && settings) {
        const overrides = {
          ...settings.overrides,
          task_memory: makeInherited ? {} : { enabled: nextEnabled },
        };
        const saved = await updateAgentToolsConfig(agentId, overrides);
        setSettings(saved);
      }
    } catch (saveError) {
      setError(saveError instanceof Error ? saveError.message : t('tools.taskMemory.saveFailed'));
    } finally {
      setSaving(false);
    }
  }

  if (loading) {
    return <div className="terminal-loading-state"><div className="loading-spinner" /><p>{t('tools.taskMemory.loading')}</p></div>;
  }
  if (scope === 'agent' ? !settings : !config) {
    return (
      <div className="terminal-loading-state" role="alert">
        <p>{error || t('tools.taskMemory.loadFailed')}</p>
        <Button variant="secondary" type="button" onClick={() => setLoadAttempt((value) => value + 1)} icon={<RefreshCw size={15} />}>{t('common.retry')}</Button>
      </div>
    );
  }

  return (
    <div className={`terminal-tool-settings-v2 ${scope === 'agent' ? 'is-agent-scope' : 'is-default-scope'}`}>
      {scope === 'agent' ? (
        <div className="tool-config-heading">
          <div className="tool-config-heading__main">
            {onBack ? (
              <IconButton type="button" variant="ghost" className="tool-config-back" onClick={onBack} label={t('tools.backToList')}>
                <ArrowLeft size={18} />
              </IconButton>
            ) : null}
            <div>
              <h2>{t('tools.taskMemory.agentConfigTitle')}</h2>
              <p>{t('tools.taskMemory.agentConfigDesc')}</p>
            </div>
          </div>
        </div>
      ) : null}
      <div className="tool-settings-form terminal-settings-form">
        <section className="settings-card basic-settings-card">
          <div className="card-header">
            <h3>{t('tools.taskMemory.basicSettings')}</h3>
            <AutoSaveIndicator status={saving ? 'saving' : error ? 'error' : 'idle'} t={t} />
          </div>
          <div className="card-body">
            <div className="setting-row">
              <div className="setting-info">
                <label>{t('tools.taskMemory.enabled')}</label>
                <p className="setting-desc">{t('tools.taskMemory.enabledDesc')}</p>
              </div>
              {scope === 'agent' ? (
                <InheritToggle
                  inherited={inherited}
                  disabled={saving}
                  onChange={(value) => void persist(settings?.defaults.task_memory?.enabled ?? true, value)}
                  label={t('tools.terminal.inheritDefault')}
                />
              ) : null}
              <label className="toggle-switch" title={enabled ? t('tools.enabled') : t('tools.disabled')}>
                <input
                  type="checkbox"
                  checked={enabled}
                  disabled={saving || inherited}
                  aria-label={t('tools.taskMemory.enabled')}
                  onChange={(event) => void persist(event.target.checked)}
                />
                <span className="toggle-slider" />
              </label>
            </div>
            <div className="task-memory-info">
              <strong>{t('tools.taskMemory.infoTitle')}</strong>
              <p>{t('tools.taskMemory.infoDesc')}</p>
            </div>
            {error ? <p className="error-text" role="alert">{error}</p> : null}
          </div>
        </section>
      </div>
    </div>
  );
}
