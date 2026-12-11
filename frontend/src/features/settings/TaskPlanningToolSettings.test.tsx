import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import type { AgentToolsConfig, AgentToolsSettings } from '../../toolTypes';
import { readAgentToolsConfig, updateAgentToolsConfig } from '../../api';
import { TaskPlanningToolSettings } from './TaskPlanningToolSettings';

vi.mock('../../api', () => ({ readAgentToolsConfig: vi.fn(), readToolDefaults: vi.fn(), updateAgentToolsConfig: vi.fn(), updateToolDefaults: vi.fn() }));

test('restoring inheritance removes the old override from the submitted object', async () => {
  localStorage.setItem('weiagent-locale', 'en');
  const defaults: AgentToolsConfig = {
    max_llm_iterations: 20,
    terminal: { enabled: true, permission_mode: 'request_approval', default_timeout_ms: 1000, approval_grants: [], allowed_cwd_roots: [] },
    web_search: { enabled: false, max_results: 5, timeout_ms: 15000, key_selection: 'sequential', sources: [], extraction: { remote_enabled: true, max_remote_attempts_per_url: 3 } },
    evidence_storage: { enabled: true, retention_days: 30, max_total_mb: 200 },
    task_planning: { enabled: true, progress_interval: 5 },
    image_generation: { enabled: false, provider_id: null, model_id: null },
    coding_agent: { enabled: false, mcp_server_id: null, project_id: null, provider_instance_id: null, model: null, runtime_mode: 'approval-required', allow_full_access: false, timeout_seconds: 900 },
  };
  const settings: AgentToolsSettings = { defaults, effective: { ...defaults, task_planning: { enabled: true, progress_interval: 9 } }, overrides: { version: 1, terminal: { approval_grants: [] }, web_search: { source_overrides: [] }, task_planning: { progress_interval: 9 }, image_generation: {}, coding_agent: {} } };
  vi.mocked(readAgentToolsConfig).mockResolvedValue(settings);
  vi.mocked(updateAgentToolsConfig).mockResolvedValue({ ...settings, effective: defaults, overrides: { ...settings.overrides, task_planning: {} } });
  render(<I18nProvider><FeedbackProvider><TaskPlanningToolSettings scope="agent" agentId="agent-a" /></FeedbackProvider></I18nProvider>);
  const inherit = await screen.findByRole('checkbox', { name: /default/i });
  fireEvent.click(inherit);
  await waitFor(() => expect(updateAgentToolsConfig).toHaveBeenCalledWith('agent-a', expect.objectContaining({ task_planning: {} })));
  expect(await screen.findByRole('spinbutton')).toHaveValue(5);
  expect(inherit).toBeChecked();
});
