import { useState, useCallback } from 'react';
import type { AppSettings } from '../types';
import { readSettings, updateSettings } from '../api';
import { defaultAvatarColor } from '../avatarPresets';

const defaultSettings: AppSettings = {
  host: '',
  port: 0,
  log_level: 'info',
  avatar_icon: 'bot',
  avatar_color: defaultAvatarColor('bot'),
  language: 'zh',
  request_timeout_seconds: 60,
  request_retry_attempts: 5,
  context_compress_threshold_percent: 85,
  goal_loop_iterations: 10000,
  llm_log_enabled: false,
  conversation_title_provider_id: null,
  conversation_title_model_id: null,
};

function normalizeSettings(settings: AppSettings): AppSettings {
  const threshold = Number(settings.context_compress_threshold_percent);
  const goalLoops = Number(settings.goal_loop_iterations);
  return {
    ...defaultSettings,
    ...settings,
    context_compress_threshold_percent: Number.isInteger(threshold)
      && threshold >= 1
      && threshold <= 99
      ? threshold
      : 85,
    goal_loop_iterations: Number.isInteger(goalLoops)
      && goalLoops >= 1
      && goalLoops <= 1_000_000
      ? goalLoops
      : 10000,
  };
}

export function useSettings() {
  const [settingsForm, setSettingsForm] = useState<AppSettings>(defaultSettings);

  const refreshSettings = useCallback(async () => {
    const next = normalizeSettings(await readSettings());
    setSettingsForm(next);
    return next;
  }, []);

  const saveSettings = useCallback(async (payload: AppSettings) => {
    const updated = normalizeSettings(await updateSettings(payload));
    setSettingsForm(updated);
    return updated;
  }, []);

  return { settingsForm, setSettingsForm, refreshSettings, saveSettings };
}

