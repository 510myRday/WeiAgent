import { memo, useEffect, useState } from 'react';

import type { AppSettings, ModelProvider } from '../../../types';
import { useI18n } from '../../../i18n';
import { Check, Copy, Info, RefreshCw } from 'lucide-react';
import { useClipboard } from '../../../hooks/useClipboard';
import { Button, IconButton } from '../../../components/ui';
import { compareNames, sortByName } from '../../../utils/sort';
import { clampCompressThreshold } from './settingsPanelUtils';

interface RuntimeSectionProps {
  settingsForm: AppSettings;
  onPatch: (patch: Partial<AppSettings>) => void;
}

export const RuntimeSection = memo(function RuntimeSection({ settingsForm, onPatch }: RuntimeSectionProps) {
  const { t } = useI18n();
  const { copy, copied } = useClipboard();
  const { host, port } = settingsForm;
  const validPort = Number.isInteger(port) && port > 0 && port <= 65535;
  const address = `http://${host === '::1' ? '[::1]' : host}:${port}`;

  return (
    <div className="runtime-settings">
      <section className="runtime-preview">
        <div>
          <span>{t('workspace.endpoint')}</span>
          <div className="runtime-address">
            {validPort ? (
              <>
                <code>{address}</code>
                <IconButton variant="ghost" label={t('workspace.copyEndpoint')} onClick={() => void copy(address)}>
                  {copied ? <Check size={17} /> : <Copy size={17} />}
                </IconButton>
              </>
            ) : <span className="error-text">{t('workspace.invalidEndpoint')}</span>}
          </div>
        </div>
        <div className="runtime-stack" aria-hidden="true"><i /><i /><i /></div>
      </section>
      <section className="form-card runtime-controls">
        <div className="runtime-row">
          <div>
            <label htmlFor="settings-host">{t('settings.host')}</label>
            <p id="host-hint">{t('workspace.localOnly')}</p>
          </div>
          <select id="settings-host" aria-describedby="host-hint" value={host} onChange={(e) => onPatch({ host: e.target.value })} required>
            <option value="127.0.0.1">127.0.0.1 · IPv4</option>
            <option value="::1">::1 · IPv6</option>
          </select>
        </div>
        <div className="runtime-row">
          <div>
            <label htmlFor="settings-port">{t('settings.port')}</label>
            <p id="port-hint">{t('workspace.portGuide')}</p>
          </div>
          <div>
            <input
              id="settings-port" type="number" min={1} max={65535} required
              aria-invalid={!validPort}
              aria-describedby={validPort ? 'port-hint' : 'settings-port-error'}
              value={port || ''}
              onChange={(e) => onPatch({ port: Number(e.target.value) })}
            />
            {!validPort && <p id="settings-port-error" className="error-text" role="alert">{t('ux.portRange')}</p>}
          </div>
        </div>
        <div className="runtime-row">
          <div>
            <label htmlFor="settings-log">{t('settings.logLevel')}</label>
            <p id="level-hint">{t('workspace.logGuide')}</p>
          </div>
          <select
            id="settings-log" aria-describedby="level-hint"
            value={settingsForm.log_level}
            onChange={(e) => onPatch({ log_level: e.target.value })}
            required
          >
            {['trace', 'debug', 'info', 'warn', 'error'].map((level) => <option key={level} value={level}>{level}</option>)}
          </select>
        </div>
      </section>
      <div className="runtime-note">
        <Info size={16} /><span><strong>{t('workspace.restartLabel')}</strong>{t('settings.restartHint')}</span>
      </div>
    </div>
  );
});

interface AgentSectionProps {
  settingsForm: AppSettings;
  providers: ModelProvider[];
  onPatch: (patch: Partial<AppSettings>) => void;
  maxLlmIterations: number;
  maxLlmIterationsLoading: boolean;
  maxLlmIterationsError: string;
  onMaxLlmIterationsChange: (value: number) => void;
  onRetryMaxLlmIterations: () => void;
}

export const AgentSection = memo(function AgentSection({
  settingsForm,
  providers,
  onPatch,
  maxLlmIterations,
  maxLlmIterationsLoading,
  maxLlmIterationsError,
  onMaxLlmIterationsChange,
  onRetryMaxLlmIterations,
}: AgentSectionProps) {
  const { t } = useI18n();
  const timeout = settingsForm.request_timeout_seconds;
  const retries = settingsForm.request_retry_attempts;
  const invalidTimeout = !Number.isInteger(timeout) || timeout < 1 || timeout > 600;
  const invalidRetries = !Number.isInteger(retries) || retries < 1 || retries > 10;
  const [maxLlmIterationsInput, setMaxLlmIterationsInput] = useState(String(maxLlmIterations));
  const [goalLoopIterationsInput, setGoalLoopIterationsInput] = useState(String(settingsForm.goal_loop_iterations ?? 10000));

  useEffect(() => {
    setMaxLlmIterationsInput(String(maxLlmIterations));
  }, [maxLlmIterations]);

  useEffect(() => {
    setGoalLoopIterationsInput(String(settingsForm.goal_loop_iterations ?? 10000));
  }, [settingsForm.goal_loop_iterations]);

  return (
    <div className="form-card entity-form narrow-form model-agent-settings-card">
      <div className="settings-field-pair">
        <label className="settings-field-pair__label settings-field-pair__label--left" htmlFor="settings-timeout">
          {t('settings.requestTimeout')}<span className="required-marker" aria-hidden="true">*</span>
        </label>
        <label className="settings-field-pair__label settings-field-pair__label--right" htmlFor="settings-retries">
          {t('settings.requestRetries')}<span className="required-marker" aria-hidden="true">*</span>
        </label>
        <p className="settings-field-pair__hint">{t('settings.agentRetryHint')}</p>
        <div className="settings-field-pair__control settings-field-pair__control--left">
          <input
            id="settings-timeout"
            type="number"
            min={1}
            max={600}
            value={timeout || ''}
            aria-invalid={invalidTimeout}
            aria-describedby={invalidTimeout ? 'timeout-error' : undefined}
            onChange={(e) => onPatch({ request_timeout_seconds: Number(e.target.value) })}
            required
          />
          {invalidTimeout && <p className="error-text" role="alert" id="timeout-error">{t('workspace.numberRange', { min: 1, max: 600 })}</p>}
        </div>
        <div className="settings-field-pair__control settings-field-pair__control--right">
          <input
            id="settings-retries"
            type="number"
            min={1}
            max={10}
            value={retries || ''}
            aria-invalid={invalidRetries}
            aria-describedby={invalidRetries ? 'retries-error' : undefined}
            onChange={(e) => onPatch({ request_retry_attempts: Number(e.target.value) })}
            required
          />
          {invalidRetries && <p className="error-text" role="alert" id="retries-error">{t('workspace.numberRange', { min: 1, max: 10 })}</p>}
        </div>
      </div>
      <div className="setting-row settings-context-policy">
        <div className="setting-info">
          <label htmlFor="settings-context-compress-threshold">
            {t('settings.contextCompressThreshold')}
            <span className="required-marker" aria-hidden="true">*</span>
          </label>
          <p className="setting-desc">{t('settings.contextCompressThresholdHint')}</p>
        </div>
        <label
          className="timeout-input settings-percent-input"
          htmlFor="settings-context-compress-threshold"
        >
          <input
            id="settings-context-compress-threshold"
            type="number"
            min={1}
            max={99}
            step={1}
            value={clampCompressThreshold(
              settingsForm.context_compress_threshold_percent ?? 85,
            )}
            onChange={(e) => onPatch({
              context_compress_threshold_percent: clampCompressThreshold(
                Number(e.target.value),
              ),
            })}
            required
          />
          <span className="unit">{t('settings.contextCompressThresholdUnit')}</span>
        </label>
      </div>
      <div className="setting-row settings-loop-policy">
        <div className="setting-info">
          <label htmlFor="settings-tool-loop-iterations">
            {t('settings.toolLoopIterations')}
            <span className="required-marker" aria-hidden="true">*</span>
          </label>
          <p className="setting-desc">{t('settings.toolLoopIterationsHint')}</p>
          {maxLlmIterationsError ? (
            <div className="settings-inline-error" role="alert">
              <span>{maxLlmIterationsError}</span>
              <Button
                variant="secondary"
                type="button"
                onClick={onRetryMaxLlmIterations}
                icon={<RefreshCw size={14} />}
              >
                {t('common.retry')}
              </Button>
            </div>
          ) : null}
        </div>
        <div className="timeout-input">
          <input
            id="settings-tool-loop-iterations"
            type="number"
            min={1}
            max={999}
            step={1}
            value={maxLlmIterationsInput}
            disabled={maxLlmIterationsLoading || Boolean(maxLlmIterationsError)}
            onChange={(event) => {
              const nextValue = event.target.value;
              setMaxLlmIterationsInput(nextValue);
              if (nextValue.trim()) onMaxLlmIterationsChange(Number(nextValue));
            }}
            onBlur={() => {
              if (!maxLlmIterationsInput.trim()) setMaxLlmIterationsInput(String(maxLlmIterations));
            }}
            required
          />
        </div>
      </div>
      <div className="setting-row settings-goal-loop">
        <div className="setting-info">
          <label htmlFor="settings-goal-loop-iterations">
            {t('settings.goalLoopIterations')}
            <span className="required-marker" aria-hidden="true">*</span>
          </label>
          <p className="setting-desc">{t('settings.goalLoopIterationsHint')}</p>
        </div>
        <div className="timeout-input">
          <input
            id="settings-goal-loop-iterations"
            type="number"
            min={1}
            max={1000000}
            step={1}
            value={goalLoopIterationsInput}
            onChange={(event) => {
              const nextValue = event.target.value;
              setGoalLoopIterationsInput(nextValue);
              if (nextValue.trim()) {
                onPatch({
                  goal_loop_iterations: Math.min(1_000_000, Math.max(1, Math.floor(Number(nextValue)) || 1)),
                });
              }
            }}
            onBlur={() => {
              if (!goalLoopIterationsInput.trim()) {
                setGoalLoopIterationsInput(String(settingsForm.goal_loop_iterations ?? 10000));
              }
            }}
            required
          />
        </div>
      </div>
      <div className="settings-field-pair conversation-title-settings-grid">
        <label className="settings-field-pair__label settings-field-pair__label--left" htmlFor="settings-conversation-title-provider">
          {t('settings.conversationTitleProvider')}
        </label>
        <label className="settings-field-pair__label settings-field-pair__label--right" htmlFor="settings-conversation-title-model">
          {t('settings.conversationTitleModel')}
        </label>
        <p className="settings-field-pair__hint">{t('settings.conversationTitleHint')}</p>
        <select
          className="settings-field-pair__control settings-field-pair__control--left"
          id="settings-conversation-title-provider"
          value={settingsForm.conversation_title_provider_id ?? ''}
          onChange={(event) => {
            const providerId = event.target.value || null;
            const provider = providers.find((item) => item.id === providerId);
            onPatch({
              conversation_title_provider_id: providerId,
              conversation_title_model_id: provider?.models.includes(settingsForm.conversation_title_model_id ?? '')
                ? settingsForm.conversation_title_model_id
                : provider?.models[0] ?? null,
            });
          }}
        >
          <option value="">{t('settings.conversationTitleDisabled')}</option>
          {sortByName(providers).map((provider) => (
            <option key={provider.id} value={provider.id}>{provider.name}</option>
          ))}
        </select>
        <select
          className="settings-field-pair__control settings-field-pair__control--right"
          id="settings-conversation-title-model"
          value={settingsForm.conversation_title_model_id ?? ''}
          onChange={(event) => onPatch({
            conversation_title_model_id: event.target.value || null,
          })}
          disabled={!settingsForm.conversation_title_provider_id}
        >
          <option value="">{t('settings.conversationTitleModelPlaceholder')}</option>
          {[...(providers.find((provider) => provider.id === settingsForm.conversation_title_provider_id)?.models ?? [])].sort(compareNames).map((model) => (
            <option key={model} value={model}>{model}</option>
          ))}
        </select>
      </div>
    </div>
  );
});
