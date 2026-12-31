import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';

import {
  connectCodingAgent,
  getMcpAuthState,
  installCodingAgentProvider,
  listCodingAgentThreads,
  loginCodingAgentProvider,
  readAgentToolsConfig,
  readCodingAgentCapabilities,
  readCodingAgentConnection,
  readCodingAgentLogs,
  readCodingReadiness,
  readCodingAgentRuntime,
  readToolDefaults,
  reauthorizeMcpServer,
  updateAgentToolsConfig,
  updateToolDefaults,
} from '../../api';
import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import type {
  AgentToolsConfig,
  AgentToolsSettings,
  CodingAgentRuntimeStatus,
  McpServer,
} from '../../toolTypes';
import { CodingAgentToolSettings } from './CodingAgentToolSettings';
import { mergeToolsConfig } from './web-search/utils';

vi.mock('../../api', () => ({
  connectCodingAgent: vi.fn(),
  createCodingAgentProject: vi.fn(),
  getMcpAuthState: vi.fn(),
  installCodingAgentProvider: vi.fn(),
  installCodingAgentRuntime: vi.fn(),
  interruptCodingAgentThread: vi.fn(),
  listCodingAgentThreads: vi.fn(),
  loginCodingAgentProvider: vi.fn(),
  logoutCodingAgentProvider: vi.fn(),
  pickDirectory: vi.fn(),
  readAgentToolsConfig: vi.fn(),
  readCodingAgentCapabilities: vi.fn(),
  readCodingAgentConnection: vi.fn(),
  readCodingAgentLogs: vi.fn(),
  readCodingReadiness: vi.fn(),
  readCodingAgentRuntime: vi.fn(),
  readToolDefaults: vi.fn(),
  reauthorizeMcpServer: vi.fn(),
  refreshCodingAgentRuntime: vi.fn(),
  refreshMcpServer: vi.fn(),
  startCodingAgentRuntime: vi.fn(),
  stopCodingAgentRuntime: vi.fn(),
  updateAgentToolsConfig: vi.fn(),
  updateCodingAgentRuntime: vi.fn(),
  updateMcpServerEnabled: vi.fn(),
  updateToolDefaults: vi.fn(),
}));

const baseConfig: AgentToolsConfig = {
  max_llm_iterations: 99,
  terminal: {
    enabled: true,
    permission_mode: 'request_approval',
    approval_grants: [],
    default_timeout_ms: 30_000,
    allowed_cwd_roots: [],
  },
  web_search: {
    enabled: false,
    max_results: 5,
    timeout_ms: 15_000,
    key_selection: 'sequential',
    sources: [],
    extraction: { remote_enabled: true, max_remote_attempts_per_url: 3 },
  },
  evidence_storage: { enabled: true, retention_days: 30, max_total_mb: 200 },
  task_planning: { enabled: true, progress_interval: 5 },
  image_generation: { enabled: false, provider_id: null, model_id: null },
  coding_agent: {
    enabled: false,
    mcp_server_id: null,
    project_id: null,
    provider_instance_id: null,
    model: null,
    runtime_mode: 'approval-required',
    allow_full_access: false,
    timeout_seconds: 900,
  },
};

const t3Server: McpServer = {
  id: 'server-t3',
  name: 'T3 Code',
  description: 'Local T3 Code orchestrator',
  enabled: true,
  supports_parallel_tool_calls: false,
  expose_tools_to_model: false,
  provider: 't3code',
  tags: ['coding-agent', 'local'],
  transport: {
    type: 'streamable_http',
    url: 'http://127.0.0.1:3773/mcp',
    headers: {},
    timeout_ms: 90_000,
  },
  tools: [],
  status: 'ready',
};

const runtimeStatus: CodingAgentRuntimeStatus = {
  platform: 'macos',
  supported: true,
  t3_code: {
    installed: true,
    executable: '/Users/test/.local/bin/t3',
    version: '1.0.0',
    source: 'path',
    running: true,
    managed: true,
    pid: 4242,
    web_url: 'http://127.0.0.1:3773',
    mcp_url: 'http://127.0.0.1:3773/mcp',
    access_url: 'http://127.0.0.1:3773/settings/access',
    providers_url: 'http://127.0.0.1:3773/settings/providers',
    log_path: '/tmp/t3-code/runtime.log',
    latest_version: '1.0.0',
    update_available: false,
    pairing_url: 'http://127.0.0.1:3773/pair#token=PAIR123',
    pairing_token: 'PAIR123',
    install_supported: true,
    install_hint: 'curl -fsSL https://t3.codes/install.sh | sh',
  },
  providers: [{
    driver_kind: 'codex',
    display_name: 'Codex',
    installed: true,
    executable: '/usr/local/bin/codex',
    version: '1.0.0',
    source: 'path',
    login_state: 'signed_out',
    login_supported: true,
    login_command: 'codex login',
    logout_supported: true,
    install_supported: true,
    install_hint: 'npm install -g @openai/codex',
    docs_url: 'https://developers.openai.com/codex/',
  }],
  operation: null,
};

const capabilities = {
  projects: [{ id: 'project-a', title: 'Alpha App', workspace_root: '/work/alpha' }],
  providers: [{
    provider_instance_id: 'codex',
    driver_kind: 'codex',
    display_name: 'Codex',
    models: [{ id: 'gpt-5', label: 'GPT-5' }],
    runtime_modes: ['approval-required', 'full-access'],
    can_run_child_task: true,
    can_run_cross_provider_child_task: true,
  }],
  inherited_provider_instance_id: 'codex',
  inherited_model: 'gpt-5',
  runtime_mode: 'approval-required',
};

function renderDefaults() {
  return render(
    <I18nProvider>
      <FeedbackProvider>
        <CodingAgentToolSettings scope="defaults" />
      </FeedbackProvider>
    </I18nProvider>,
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.setItem('weiagent-locale', 'zh');
  vi.mocked(readToolDefaults).mockResolvedValue(structuredClone(baseConfig));
  vi.mocked(readCodingAgentConnection).mockResolvedValue(null);
  vi.mocked(getMcpAuthState).mockResolvedValue({ status: 'idle', browser_opened: false });
  vi.mocked(readCodingReadiness).mockResolvedValue({ ready: true, next: 'ready', capabilities, resolved: {
    project: capabilities.projects[0], selection: { instanceId: 'codex', model: 'gpt-5' },
  } });
  vi.mocked(readCodingAgentCapabilities).mockResolvedValue(capabilities);
  vi.mocked(readCodingAgentRuntime).mockResolvedValue(structuredClone(runtimeStatus));
  vi.mocked(listCodingAgentThreads).mockResolvedValue([]);
  vi.mocked(updateToolDefaults).mockImplementation(async (config) => config);
});

test('connects to a local T3 Code endpoint and enables the built-in tool', async () => {
  const user = userEvent.setup();
  vi.mocked(connectCodingAgent).mockResolvedValue({
    server: t3Server,
    auth: { status: 'connected', browser_opened: false },
  });

  renderDefaults();

  const connect = await screen.findByRole('button', { name: '连接并检测' });
  await user.click(connect);

  await waitFor(() => expect(connectCodingAgent).toHaveBeenCalledWith('http://127.0.0.1:3773/mcp', null));
  await waitFor(() => expect(updateToolDefaults).toHaveBeenCalledWith(expect.objectContaining({
    coding_agent: expect.objectContaining({
      enabled: true,
      mcp_server_id: 'server-t3',
    }),
  })));

  const enabled = screen.getByRole('checkbox', { name: '启用 T3 Code' });
  await waitFor(() => expect(enabled).toBeEnabled());
  expect(enabled).toBeChecked();
  expect(await screen.findByText('Alpha App')).toBeInTheDocument();
});

test('disables the T3 Code update action when the installed version is current', async () => {
  renderDefaults();

  const update = await screen.findByRole('button', { name: '已是最新版本' });
  expect(update).toBeDisabled();
  expect(update).toHaveAttribute('title', '最新版本 1.0.0');
});

test('enables the T3 Code update action when a newer release exists', async () => {
  const status = structuredClone(runtimeStatus);
  status.t3_code.latest_version = '1.1.0';
  status.t3_code.update_available = true;
  vi.mocked(readCodingAgentRuntime).mockResolvedValue(status);

  renderDefaults();

  const update = await screen.findByRole('button', { name: '更新 T3 Code' });
  expect(update).toBeEnabled();
});

test('shows the T3 browser pairing token with copy and open actions', async () => {
  renderDefaults();

  const user = userEvent.setup();
  await user.click(await screen.findByText('T3 Code 运行环境'));
  await user.click(await screen.findByText('浏览器配对'));
  expect(screen.queryByText('PAIR123')).toBeNull();
  await user.click(await screen.findByText('显示配对码'));
  expect(readCodingAgentRuntime).toHaveBeenLastCalledWith(true);
  expect(await screen.findByText('PAIR123')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: '复制配对码' })).toBeEnabled();
  expect(screen.getByRole('button', { name: '打开配对链接' })).toBeEnabled();
});

test('does not persist an invalid timeout value', async () => {
  renderDefaults();

  const timeout = await screen.findByLabelText('等待时限');
  fireEvent.change(timeout, { target: { value: '10' } });
  fireEvent.blur(timeout);

  expect(screen.getByText('请输入 60–3600 的整数秒。')).toBeInTheDocument();
  expect(updateToolDefaults).not.toHaveBeenCalled();
});

test('restoring inherited timeout removes the agent override', async () => {
  const user = userEvent.setup();
  const defaults = structuredClone(baseConfig);
  const effective = structuredClone(baseConfig);
  effective.coding_agent = {
    ...effective.coding_agent,
    enabled: true,
    mcp_server_id: t3Server.id,
    timeout_seconds: 120,
  };
  const settings: AgentToolsSettings = {
    defaults,
    effective,
    overrides: {
      version: 1,
      terminal: { approval_grants: [] },
      web_search: { source_overrides: [] },
      task_planning: {},
      image_generation: {},
      coding_agent: { enabled: true, mcp_server_id: t3Server.id, timeout_seconds: 120 },
    },
  };
  vi.mocked(readAgentToolsConfig).mockResolvedValue(settings);
  vi.mocked(readCodingAgentConnection).mockResolvedValue({
    server: t3Server,
    auth: { status: 'connected', browser_opened: false },
  });
  vi.mocked(updateAgentToolsConfig).mockResolvedValue(settings);

  render(
    <I18nProvider>
      <FeedbackProvider>
        <CodingAgentToolSettings scope="agent" agentId="agent-a" />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const timeout = await screen.findByLabelText('等待时限');
  const row = timeout.closest('.setting-row');
  expect(row).not.toBeNull();
  await user.click(within(row as HTMLElement).getByRole('checkbox', { name: '跟随默认设置' }));

  await waitFor(() => expect(updateAgentToolsConfig).toHaveBeenCalledWith(
    'agent-a',
    expect.objectContaining({
      coding_agent: expect.not.objectContaining({ timeout_seconds: expect.anything() }),
    }),
  ));
});

test('offers reauthorization when T3 Code needs a login', async () => {
  const user = userEvent.setup();
  const defaults = structuredClone(baseConfig);
  defaults.coding_agent.mcp_server_id = t3Server.id;
  vi.mocked(readToolDefaults).mockResolvedValue(defaults);
  vi.mocked(readCodingAgentConnection).mockResolvedValue({
    server: { ...t3Server, status: 'offline' },
    auth: { status: 'auth_pending', browser_opened: false },
  });
  vi.mocked(getMcpAuthState).mockResolvedValue({ status: 'auth_pending', browser_opened: false });
  vi.mocked(reauthorizeMcpServer).mockResolvedValue({ status: 'connected', browser_opened: true });

  renderDefaults();

  const reauthorize = await screen.findByRole('button', { name: '重新登录' });
  await user.click(reauthorize);
  await waitFor(() => expect(reauthorizeMcpServer).toHaveBeenCalledWith('server-t3'));
  expect(screen.getByText('已登录并连接')).toBeInTheDocument();
});

test.each([null, '1.0.0'])('hides provider updates when latest is unknown or current (%s)', async latest => {
  const status = structuredClone(runtimeStatus);
  status.providers[0].latest_version = latest;
  status.providers[0].update_available = false;
  vi.mocked(readCodingAgentRuntime).mockResolvedValue(status);
  renderDefaults();
  const row = within(await screen.findByRole('group', { name: 'Codex' }));
  expect(row.queryByRole('button', { name: /更新|安装/ })).toBeNull();
  expect(row.getByRole('button', { name: '登录' })).toBeEnabled();
  expect(installCodingAgentProvider).not.toHaveBeenCalled();
});

test.each([
  ['1.1.0', null, '1.1.0 · 已更新'],
  ['1.0.0', null, '1.0.0 · 版本未变化'],
  ['1.0.0', 'installer failed', 'installer failed'],
] as const)('reports the active Codex update result in its own row (%s, %s)', async (version, error, expected) => {
  const user = userEvent.setup();
  const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true);
  const status = structuredClone(runtimeStatus);
  status.providers[0].install_hint = 'codex update';
  status.providers[0].latest_version = '1.1.0';
  status.providers[0].update_available = true;
  vi.mocked(readCodingAgentRuntime).mockResolvedValue(status);
  const completed = structuredClone(status);
  completed.providers[0].version = version;
  completed.providers[0].update_available = version !== '1.1.0';
  completed.operation = {
    kind: 'install_provider', provider: 'codex', message: 'Updating Codex',
    started_at: new Date().toISOString(), in_progress: false, error,
  };
  vi.mocked(installCodingAgentProvider).mockResolvedValue(completed);
  try {
    renderDefaults();
    const row = within(await screen.findByRole('group', { name: 'Codex' }));
    const update = row.getByRole('button', { name: '更新' });
    expect(update).toHaveAttribute('title', '最新版本 1.1.0');
    await user.click(update);
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining('codex update'));
    expect(installCodingAgentProvider).toHaveBeenCalledWith('codex');
    expect(await row.findByText(expected, { exact: false })).toBeInTheDocument();
    expect(Boolean(row.queryByRole('button', { name: '更新' }))).toBe(version !== '1.1.0');
  } finally {
    confirm.mockRestore();
  }
});

test('starts and reports the Codex CLI sign-in flow from the provider card', async () => {
  const user = userEvent.setup();
  const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true);
  vi.mocked(loginCodingAgentProvider).mockResolvedValue({
    ...structuredClone(runtimeStatus),
    operation: {
      kind: 'login_provider',
      provider: 'codex',
      message: 'Signing in to Codex',
      started_at: new Date().toISOString(),
      in_progress: true,
    },
  });

  renderDefaults();

  const signIn = await screen.findByRole('button', { name: '登录' });
  await user.click(signIn);

  await waitFor(() => expect(loginCodingAgentProvider).toHaveBeenCalledWith('codex'));
  expect(await screen.findByText('正在登录 Codex，请在浏览器中完成...')).toBeInTheDocument();
  confirm.mockRestore();
});


test('automatic selection overrides global selections instead of inheriting them', () => {
  const defaults = structuredClone(baseConfig);
  defaults.coding_agent.project_id = 'global-project';
  defaults.coding_agent.provider_instance_id = 'global-provider';
  defaults.coding_agent.model = 'global-model';
  const overrides: AgentToolsSettings['overrides'] = {
    version: 1, terminal: { approval_grants: [] }, web_search: { source_overrides: [] },
    task_planning: {}, image_generation: {}, coding_agent: { project_id: null, provider_instance_id: null, model: null },
  };
  const merged = mergeToolsConfig(defaults, overrides);
  expect(merged.coding_agent.project_id).toBeNull();
  expect(merged.coding_agent.provider_instance_id).toBeNull();
  expect(merged.coding_agent.model).toBeNull();
  delete overrides.coding_agent.project_id;
  expect(mergeToolsConfig(defaults, overrides).coding_agent.project_id).toBe('global-project');
  overrides.coding_agent = { provider_instance_id: 'different-provider' };
  expect(mergeToolsConfig(defaults, overrides).coding_agent.model).toBeNull();

});

test('failed save restores the previously persisted enabled state', async () => {
  const config = structuredClone(baseConfig);
  config.coding_agent.mcp_server_id = t3Server.id;
  vi.mocked(readToolDefaults).mockResolvedValue(config);
  vi.mocked(updateToolDefaults).mockRejectedValue(new Error('save rejected'));
  renderDefaults();
  const enabled = await screen.findByRole('checkbox', { name: '启用 T3 Code' });
  await userEvent.setup().click(enabled);
  await screen.findAllByText('save rejected');
  expect(enabled).not.toBeChecked();
  expect(enabled).toBeEnabled();
  expect(readCodingAgentConnection).toHaveBeenCalledWith(t3Server.id);
});


test('localizes Codex effort and preserves the provider values when choosing and resetting a level', async () => {
  const user = userEvent.setup();
  vi.mocked(readToolDefaults).mockResolvedValue({
    ...baseConfig,
    coding_agent: { ...baseConfig.coding_agent, mcp_server_id: t3Server.id, model_options: { serviceTier: 'priority' } },
  });
  vi.mocked(readCodingReadiness).mockResolvedValue({
    ready: true, next: 'ready', capabilities: {
      ...capabilities,
      providers: [{ ...capabilities.providers[0], models: [{ id: 'gpt-5', options: [
        { id: 'serviceTier', values: ['default', 'priority'] },
        { id: 'reasoningEffort', values: ['medium', 'high', 'xhigh', 'custom'], default: 'medium' },
      ] }] }],
    },
  });
  renderDefaults();
  const effort = await screen.findByLabelText('思考等级');
  expect(effort).toBeVisible();
  expect(effort).toHaveDisplayValue('模型默认 · 中');
  expect(effort).toHaveTextContent('超高');
  expect(effort).toHaveTextContent('custom');
  expect(screen.getByLabelText('服务等级').closest('details')).not.toHaveAttribute('open');
  await user.selectOptions(effort, '高');
  await waitFor(() => expect(updateToolDefaults).toHaveBeenCalledWith(expect.objectContaining({
    coding_agent: expect.objectContaining({ model_options: { serviceTier: 'priority', reasoningEffort: 'high' } }),
  })));
  await waitFor(() => expect(effort).toBeEnabled());
  await user.selectOptions(effort, '');
  await waitFor(() => expect(updateToolDefaults).toHaveBeenLastCalledWith(expect.objectContaining({
    coding_agent: expect.objectContaining({ model_options: { serviceTier: 'priority' } }),
  })));
});

test('connecting preserves settings saved while the connection was pending', async () => {
  let finishConnect!: (value: { server: McpServer; auth: { status: 'connected'; browser_opened: boolean } }) => void;
  vi.mocked(connectCodingAgent).mockReturnValue(new Promise((resolve) => { finishConnect = resolve; }));
  renderDefaults();
  await userEvent.setup().click(await screen.findByRole('button', { name: '连接并检测' }));
  const timeout = await screen.findByLabelText('等待时限');
  fireEvent.change(timeout, { target: { value: '1200' } });
  fireEvent.blur(timeout);
  await waitFor(() => expect(updateToolDefaults).toHaveBeenCalledWith(expect.objectContaining({ coding_agent: expect.objectContaining({ timeout_seconds: 1200 }) })));
  await act(async () => { finishConnect({ server: t3Server, auth: { status: 'connected', browser_opened: false } }); });
  await waitFor(() => expect(updateToolDefaults).toHaveBeenLastCalledWith(expect.objectContaining({ coding_agent: expect.objectContaining({ mcp_server_id: t3Server.id, timeout_seconds: 1200 }) })));
});

test('opening runtime logs starts just one request', async () => {
  vi.mocked(readCodingAgentLogs).mockResolvedValue({ path: 'runtime.log', lines: ['ready for requests'] });
  renderDefaults();
  fireEvent.click(await screen.findByText('T3 Code 运行环境'));
  fireEvent.click(await screen.findByText('查看日志'));
  expect(await screen.findByText('ready for requests')).toBeVisible();
  expect(readCodingAgentLogs).toHaveBeenCalledOnce();
});
