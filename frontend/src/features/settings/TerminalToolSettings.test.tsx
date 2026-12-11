import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';

import {
  listToolProcesses,
  pickDirectory,
  readAgentToolsConfig,
  readEnvironmentRuntime,
  readToolDefaults,
} from '../../api';
import type { AgentToolsSettings } from '../../toolTypes';
import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import { TerminalToolSettings } from './TerminalToolSettings';

vi.mock('../../api', () => ({
  installEnvironmentComponent: vi.fn(),
  listToolProcesses: vi.fn(),
  pickDirectory: vi.fn(),
  readAgentToolsConfig: vi.fn(),
  readEnvironmentRuntime: vi.fn(),
  readToolDefaults: vi.fn(),
  refreshEnvironmentComponent: vi.fn(),
  stopToolProcess: vi.fn(),
  updateAgentToolsConfig: vi.fn(),
  updateToolDefaults: vi.fn(),
}));

vi.mock('./WebSearchToolSettings', () => ({
  WebSearchToolSettings: () => null,
}));

vi.mock('../tools/McpAgentToolSettings', () => ({
  McpAgentToolSettings: () => null,
}));

const toolDefaults = {
  max_llm_iterations: 99,
  terminal: {
    enabled: true,
    permission_mode: 'request_approval' as const,
    approval_grants: [],
    default_timeout_ms: 30_000,
    allowed_cwd_roots: [],
  },
  web_search: {
    enabled: false,
    max_results: 5,
    timeout_ms: 15_000,
    key_selection: 'sequential' as const,
    extraction: {
      remote_enabled: true,
      max_remote_attempts_per_url: 3,
    },
    sources: [],
  },
  evidence_storage: {
    enabled: true,
    retention_days: 30,
    max_total_mb: 200,
  },
  task_planning: {
    enabled: true,
    progress_interval: 5,
  },
  image_generation: {
    enabled: false,
    provider_id: null,
    model_id: null,
  },
  coding_agent: {
    enabled: false,
    mcp_server_id: null,
    project_id: null,
    provider_instance_id: null,
    model: null,
    runtime_mode: 'approval-required' as const,
    allow_full_access: false,
    timeout_seconds: 900,
  },
};

function renderSettings() {
  return render(
    <I18nProvider>
      <FeedbackProvider>
        <TerminalToolSettings scope="defaults" />
      </FeedbackProvider>
    </I18nProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.setItem('weiagent-locale', 'zh');
  vi.mocked(readToolDefaults).mockResolvedValue(structuredClone(toolDefaults));
  vi.mocked(readEnvironmentRuntime).mockResolvedValue({
    supported: true,
    available: true,
    managed_installed: true,
    installing: false,
    target_version: '0.145.0',
    update_available: false,
    components: [],
  });
  vi.mocked(listToolProcesses).mockResolvedValue([]);
  vi.mocked(pickDirectory).mockResolvedValue({ path: 'D:\\Code_Save\\rust\\WeiAgent' });
});

test('browsing fills the path input and keeps add as the confirmation step', async () => {
  const user = userEvent.setup();
  renderSettings();

  const browseButton = await screen.findByRole('button', { name: '浏览' });
  const pathInput = screen.getByPlaceholderText('输入文件夹的完整路径');
  const addButton = screen.getByRole('button', { name: '添加' });

  expect(addButton).toBeDisabled();
  await user.click(browseButton);

  await waitFor(() => expect(pathInput).toHaveValue('D:\\Code_Save\\rust\\WeiAgent'));
  expect(pickDirectory).toHaveBeenCalledWith(undefined);
  expect(addButton).toBeEnabled();

  await user.click(addButton);
  const selectedPath = screen.getByText('D:\\Code_Save\\rust\\WeiAgent');
  expect(selectedPath).toBeVisible();
  expect(selectedPath.closest('li')).toHaveClass('allowed-root-item');
  expect(pathInput).toHaveValue('');
});

test('manual path entry still uses the existing add flow', async () => {
  const user = userEvent.setup();
  renderSettings();

  const pathInput = await screen.findByPlaceholderText('输入文件夹的完整路径');
  await user.type(pathInput, 'D:\\Projects\\Manual');
  await user.click(screen.getByRole('button', { name: '添加' }));

  expect(screen.getByText('D:\\Projects\\Manual')).toBeVisible();
  expect(pickDirectory).not.toHaveBeenCalled();
});

test('agent overview follows global enabled state and locks local controls', async () => {
  const user = userEvent.setup();
  const agentDefaults = structuredClone(toolDefaults);
  agentDefaults.terminal.enabled = false;
  const agentSettings: AgentToolsSettings = {
    defaults: agentDefaults,
    overrides: {
      version: 1,
      terminal: { approval_grants: [] },
      web_search: { source_overrides: [] },
      task_planning: {},
      image_generation: {},
      coding_agent: {},
    },
    effective: structuredClone(agentDefaults),
  };
  vi.mocked(readAgentToolsConfig).mockResolvedValue(agentSettings);

  render(
    <I18nProvider>
      <FeedbackProvider>
        <TerminalToolSettings scope="agent" agentId="agent-1" />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const row = (await screen.findByText('终端')).closest('.agent-tool-row');
  expect(row).not.toBeNull();
  const scopedRow = row as HTMLElement;
  const inheritance = within(scopedRow).getByRole('checkbox', { name: '跟随默认设置' });
  const enabled = within(scopedRow).getByRole('checkbox', { name: '启用' });
  const edit = within(scopedRow).getByRole('button', { name: '编辑工具配置' });

  expect(inheritance).toBeChecked();
  expect(enabled).not.toBeChecked();
  expect(enabled).toBeDisabled();
  expect(edit).toBeDisabled();

  await user.click(inheritance);
  expect(enabled).toBeEnabled();
  expect(edit).toBeEnabled();
});
