import type { ComponentProps } from 'react';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, test, vi } from 'vitest';

import type { AppSettings, ModelProvider } from '../../types';
import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import { WorkspaceNavigationContext } from '../../components/layout/WorkspaceNavigation';
import { SettingsPanel } from './SettingsPanel';
import { chatGpt } from '../../api/chatgpt';
import { clearNewProviderDraft } from './settings-panel/newProviderDraft';
import { readToolDefaults, updateToolDefaults } from '../../api';

vi.mock('../../api/chatgpt', () => ({
  chatGpt: { status: vi.fn(), callback: vi.fn(), login: vi.fn(), logout: vi.fn(), catalog: vi.fn(), cancel: vi.fn() },
}));

vi.mock('../../api', () => ({
  fetchModels: vi.fn().mockResolvedValue([]),
  fetchModelsForProvider: vi.fn().mockResolvedValue([]),
  listIpProxies: vi.fn().mockResolvedValue([]),
  readToolDefaults: vi.fn(),
  updateToolDefaults: vi.fn(),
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

const settings: AppSettings = {
  host: '127.0.0.1',
  port: 3000,
  log_level: 'info',
  avatar_icon: 'bot',
  avatar_color: '#07c160',
  language: 'zh',
  request_timeout_seconds: 60,
  request_retry_attempts: 5,
  context_compress_threshold_percent: 85,
  goal_loop_iterations: 10000,
  llm_log_enabled: false,
  conversation_title_provider_id: null,
  conversation_title_model_id: null,
};

beforeEach(() => {
  localStorage.setItem('weiagent-locale', 'zh');
  clearNewProviderDraft();
  vi.mocked(readToolDefaults).mockResolvedValue(structuredClone(toolDefaults));
  vi.mocked(updateToolDefaults).mockImplementation(async (config) => config);
});

const existingProvider: ModelProvider = {
  id: 'provider-1',
  provider_type: 'openai_compatible',
  name: '已有提供商',
  base_url: 'https://api.example.com/v1',
  has_api_key: true,
  masked_api_keys: ['****-key'],
  key_strategy: 'failover',
  models: ['gpt-test'],
  model_configs: [],
  extra_body: null,
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

test('agent settings exposes and saves the tool LOOP limit', async () => {
  const user = userEvent.setup();
  render(panelTree({ initialSection: 'agent' }));

  const input = await screen.findByLabelText(/^工具 LOOP 次数/);
  await waitFor(() => expect(input).toBeEnabled());
  expect(input).toHaveValue(99);
  expect(screen.getByText(/达到这个次数后，将停止继续调用工具并结束当前会话/)).toBeInTheDocument();

  await user.clear(input);
  await user.type(input, '12');

  await waitFor(() => expect(updateToolDefaults).toHaveBeenCalledWith(expect.objectContaining({
    max_llm_iterations: 12,
  })));
});

test('agent settings exposes the configurable goal-mode LOOP limit', async () => {
  const user = userEvent.setup();
  const onSettingsFormChange = vi.fn();
  render(panelTree({ initialSection: 'agent', onSettingsFormChange }));

  const input = await screen.findByLabelText(/^目标模式 LOOP 次数/);
  expect(input).toHaveValue(10000);
  expect(screen.getByText(/默认 10000 次，范围 1–1000000/)).toBeInTheDocument();

  await user.clear(input);
  await user.type(input, '20000');

  await waitFor(() => expect(onSettingsFormChange).toHaveBeenLastCalledWith(expect.objectContaining({
    goal_loop_iterations: 20000,
  })));
});

test('keeps the contextual return action in the model settings header action group', () => {
  const onReturn = vi.fn();
  const { container } = render(
    <WorkspaceNavigationContext.Provider
      value={{ label: '返回智能体', onReturn, destination: 'agents' }}
    >
      {panelTree()}
    </WorkspaceNavigationContext.Provider>,
  );

  const returnButton = screen.getByRole('button', { name: '返回智能体' });
  expect(container.querySelector('.pane-actions')).toContainElement(returnButton);
});

function panelTree(overrides: Partial<ComponentProps<typeof SettingsPanel>> = {}) {
  return (
    <I18nProvider>
      <FeedbackProvider>
        <SettingsPanel
          settingsForm={settings}
          onSettingsFormChange={() => {}}
          onSettingsSave={vi.fn().mockResolvedValue(settings)}
          providers={[]}
          activeProviderId=""
          initialSection="providers"
          onProviderChange={() => {}}
          onProviderAdd={vi.fn()}
          onProviderEdit={vi.fn()}
          onProviderRemove={vi.fn()}
          onOpenMain={() => {}}
          onBackToList={() => {}}
          {...overrides}
        />
      </FeedbackProvider>
    </I18nProvider>
  );
}

test('provider templates populate and lock fixed connection fields while custom stays editable', async () => {
  const user = userEvent.setup();
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <SettingsPanel
          settingsForm={settings}
          onSettingsFormChange={() => {}}
          onSettingsSave={vi.fn().mockResolvedValue(settings)}
          providers={[]}
          activeProviderId=""
          initialSection="providers"
          onProviderChange={() => {}}
          onProviderAdd={vi.fn()}
          onProviderEdit={vi.fn()}
          onProviderRemove={vi.fn()}
          onOpenMain={() => {}}
          onBackToList={() => {}}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const pickerActions = container.querySelector<HTMLElement>('.provider-picker-actions');
  expect(pickerActions).not.toBeNull();

  await user.click(within(pickerActions!).getByRole('button', { name: '选择模板' }));

  expect(screen.getByRole('heading', { name: '选择提供商模板' })).toBeInTheDocument();
  const featuredTemplate = document.querySelector<HTMLElement>('.provider-template-featured');
  expect(featuredTemplate).not.toBeNull();
  const templateGrid = document.querySelector<HTMLElement>('.provider-template-grid');
  expect(templateGrid).not.toBeNull();
  const customTemplate = within(featuredTemplate!).getByRole('button');
  expect(customTemplate).toHaveAccessibleName(/自定义连接/);
  expect(customTemplate).toHaveTextContent('适用于私有部署、代理网关及其他兼容模型服务。');
  expect(customTemplate).toHaveTextContent('灵活配置');
  const openAiTemplate = screen.getByRole('button', { name: /OpenAI 官方 API/ });
  expect(openAiTemplate).toBeInTheDocument();
  expect(openAiTemplate.querySelector('img')).toHaveAttribute('src', '/model-providers/openai.svg');
  expect(templateGrid!.querySelectorAll('img')).toHaveLength(22);
  expect(screen.getByRole('button', { name: /Google Gemini API/ })).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /Anthropic 官方 API/ })).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /Kimi 开放平台/ })).toBeInTheDocument();
  expect(screen.getByRole('button', { name: /智谱 AI 开放平台/ })).toBeInTheDocument();
  const newTemplates = [
    ['NVIDIA NIM', '/model-providers/nvidia.svg', 'https://integrate.api.nvidia.com/v1'],
    ['阿里云百炼', '/model-providers/alibaba-bailian.svg', 'https://dashscope.aliyuncs.com/compatible-mode/v1'],
    ['OpenRouter', '/model-providers/openrouter.svg', 'https://openrouter.ai/api/v1'],
    ['硅基流动', '/model-providers/siliconflow.svg', 'https://api.siliconflow.cn/v1'],
    ['魔搭社区', '/model-providers/modelscope.svg', 'https://api-inference.modelscope.cn/v1'],
    ['火山引擎', '/model-providers/volcengine.svg', 'https://ark.cn-beijing.volces.com/api/v3'],
    ['腾讯混元', '/model-providers/hunyuan.svg', 'https://api.hunyuan.cloud.tencent.com/v1'],
    ['百度千帆', '/model-providers/baidu-qianfan.svg', 'https://qianfan.baidubce.com/v2'],
    ['美团龙猫', '/model-providers/longcat.svg', 'https://api.longcat.chat/openai'],
    ['小米 MiMo', '/model-providers/xiaomi-mimo.svg', 'https://api.xiaomimimo.com/v1'],
    ['阶跃星辰', '/model-providers/stepfun.svg', 'https://api.stepfun.com/v1'],
    ['xAI Grok', '/model-providers/grok.svg', 'https://api.x.ai/v1'],
    ['MiniMax', '/model-providers/minimax.svg', 'https://api.minimaxi.com/v1'],
    ['Z\\.ai', '/model-providers/zai.svg', 'https://api.z.ai/api/paas/v4'],
    ['OpenCode Zen', '/model-providers/opencode.svg', 'https://opencode.ai/zen/v1'],
  ] as const;
  for (const [name, iconPath, url] of newTemplates) {
    const template = screen.getByRole('button', { name: new RegExp(name) });
    expect(template.querySelector('img')).toHaveAttribute('src', iconPath);
    expect(template).toHaveTextContent(url);
  }

  const templateSearch = screen.getByPlaceholderText('搜索提供商、接口或服务地址');
  await user.type(templateSearch, 'api.x.ai');
  expect(screen.getByRole('button', { name: /xAI Grok/ })).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: /OpenAI 官方 API/ })).not.toBeInTheDocument();

  await user.clear(templateSearch);
  await user.type(templateSearch, '没有这个服务');
  expect(screen.getByRole('status')).toHaveTextContent('没有匹配的提供商');
  await user.click(screen.getByRole('button', { name: '清除搜索' }));
  expect(templateSearch).toHaveValue('');

  await user.click(screen.getByRole('button', { name: /DeepSeek 官方 API/ }));

  const providerName = screen.getByLabelText(/^名称/);
  const apiMode = screen.getByLabelText(/^接口模式/);
  const baseUrl = screen.getByLabelText(/^Base URL/);
  await waitFor(() => expect(providerName).toHaveValue('DeepSeek 官方 API'));
  expect(apiMode).toHaveValue('openai_compatible');
  expect(apiMode).toBeDisabled();
  expect(baseUrl).toHaveValue('https://api.deepseek.com/v1');
  expect(baseUrl).toBeDisabled();

  await user.click(within(pickerActions!).getByRole('button', { name: '选择模板' }));
  await user.click(screen.getByRole('button', { name: /自定义连接/ }));

  await waitFor(() => expect(providerName).toHaveValue(''));
  expect(apiMode).toHaveValue('openai_compatible');
  expect(apiMode).toBeEnabled();
  expect(baseUrl).toHaveValue('https://api.openai.com/v1');
  expect(baseUrl).toBeEnabled();
});

test('ChatGPT uses a separate page and leaves the OpenAI API editor intact', async () => {
  const user = userEvent.setup();
  const { container } = render(panelTree());
  await user.click(screen.getByRole('button', { name: '选择模板' }));
  const grid = document.querySelector('.provider-template-grid')!;
  expect(grid.children[1]).toHaveTextContent('OpenAI · ChatGPT 订阅');
  await user.click(screen.getByRole('button', { name: /OpenAI · ChatGPT 订阅/ }));
  expect(await screen.findByRole('button', { name: '使用 ChatGPT 继续' })).toBeInTheDocument();
  expect(container.querySelector('.provider-editor, #provider-api-key-input, #provider-base-url')).toBeNull();
  await user.click(screen.getByRole('button', { name: '选择模板' }));
  await user.click(screen.getByRole('button', { name: /OpenAI 官方 API/ }));
  expect(await screen.findByLabelText(/^Base URL/)).toHaveValue('https://api.openai.com/v1');
  expect(container.querySelector('#provider-api-key-input')).toBeInTheDocument();
  expect(container.querySelector('.chatgpt-subscription')).toBeNull();
});

test('subscription login stops offering a callback after the browser returns', async () => {
  const user = userEvent.setup();
  const provider: ModelProvider = {
    ...existingProvider, provider_type: 'chatgpt_subscription', masked_api_keys: [], has_api_key: false,
  };
  const pending = { signed_in: false, pending: true, exchanging: false, email: null, error: null };
  vi.mocked(chatGpt.status).mockResolvedValue(pending);
  render(panelTree({ activeProviderId: provider.id, providers: [provider] }));
  await user.click(await screen.findByText('浏览器无法打开本机回调页？'));
  const input = screen.getByLabelText('本次登录的回调地址');
  const sample = 'http://127.0.0.1:43321/auth/callback?state=example&code=example';
  await user.click(input);
  await user.paste(sample);
  vi.mocked(chatGpt.callback).mockResolvedValue(undefined);
  vi.mocked(chatGpt.status).mockResolvedValue({ ...pending, exchanging: true });
  await user.click(screen.getByRole('button', { name: '提交回调' }));
  expect(chatGpt.callback).toHaveBeenCalledWith(provider.id, sample);
  expect(await screen.findByText('正在验证')).toBeInTheDocument();
  expect(screen.queryByLabelText('本次登录的回调地址')).toBeNull();
  expect(screen.getByText(/无需复制链接/)).toBeInTheDocument();
});

test('subscription shows connection failure separately from callback timeout', async () => {
  const provider: ModelProvider = { ...existingProvider, provider_type: 'chatgpt_subscription' };
  vi.mocked(chatGpt.status).mockResolvedValue({
    signed_in: false, pending: false, email: null, error: 'invalid request: Could not connect to ChatGPT',
  });
  render(panelTree({ activeProviderId: provider.id, providers: [provider] }));
  expect(await screen.findByRole('alert')).toHaveTextContent('未能连接 OpenAI 授权服务');
  expect(screen.getByRole('button', { name: '默认网络' })).toBeEnabled();
  expect(screen.queryByText('等待授权')).toBeNull();
});

test('the subscription proxy can be cleared independently of its models', async () => {
  const user = userEvent.setup();
  const provider: ModelProvider = {
    ...existingProvider, provider_type: 'chatgpt_subscription', proxy_url: 'http://127.0.0.1:8765',
  };
  vi.mocked(chatGpt.status).mockResolvedValue({ signed_in: false, pending: false, email: null, error: null });
  const onProviderEdit = vi.fn().mockResolvedValue(provider);
  render(panelTree({ activeProviderId: provider.id, providers: [provider], onProviderEdit }));
  expect(screen.getByText('订阅代理')).toBeInTheDocument();
  await user.click(await screen.findByRole('button', { name: /当前代理不在 IP 代理列表中/ }));
  const picker = await screen.findByRole('dialog');
  expect(picker).toHaveTextContent('此账号的所有订阅请求');
  await user.click(within(picker).getByRole('option', { name: /不使用代理/ }));
  expect(onProviderEdit).toHaveBeenCalledWith(provider.id, { proxy_url: null });
});

test('a signed-in subscription only fetches its initial catalog on click and can sign out', async () => {
  const user = userEvent.setup();
  const provider: ModelProvider = {
    ...existingProvider, provider_type: 'chatgpt_subscription', base_url: 'https://api.openai.com/v1',
    has_api_key: false, masked_api_keys: [], models: [],
  };
  const session = { signed_in: true, pending: false, email: 'example@example.org', error: null };
  vi.mocked(chatGpt.status).mockResolvedValue(session);
  vi.mocked(chatGpt.catalog).mockClear().mockResolvedValue([
    { slug: 'model-id', display_name: 'Example Model', context_size: 18000, multimodal: true, thinking: true },
  ]);
  const onProviderEdit = vi.fn().mockResolvedValue(provider);
  render(panelTree({ activeProviderId: provider.id, providers: [provider], onProviderEdit }));
  await user.click(await screen.findByRole('button', { name: '知道了' }));
  expect(await screen.findByText('example@example.org')).toBeInTheDocument();
  expect(chatGpt.catalog).not.toHaveBeenCalled();
  await user.click(screen.getByRole('button', { name: '获取模型' }));
  expect(chatGpt.catalog).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(onProviderEdit).toHaveBeenCalledWith(provider.id, {
    models: ['model-id'],
    model_configs: [{ model_id: 'model-id', context_size: 18000, multimodal: true, thinking: true }],
  }));
  expect(screen.getByRole('link', { name: '管理用量' })).toHaveAttribute('href', 'https://chatgpt.com/settings/usage');
  vi.mocked(chatGpt.status).mockResolvedValue({ ...session, signed_in: false });
  vi.mocked(chatGpt.logout).mockResolvedValue({ revoked: true });
  await user.click(screen.getByRole('button', { name: '退出登录' }));
  expect(chatGpt.logout).toHaveBeenCalledWith(provider.id);
  await waitFor(() => expect(screen.getByRole('button', { name: '使用 ChatGPT 继续' })).toBeEnabled());
});

test('subscription selection persists across sync, including when all models are disabled', async () => {
  const user = userEvent.setup();
  const configs = ['alpha', 'beta'].map((model_id) => ({
    model_id, context_size: 32000, multimodal: true, thinking: false,
  }));
  const provider: ModelProvider = {
    ...existingProvider, id: 'subscription', provider_type: 'chatgpt_subscription',
    models: ['alpha', 'beta'], model_configs: configs,
  };
  localStorage.setItem('weiagent:chatgpt:welcome:' + provider.id, 'seen');
  vi.mocked(chatGpt.status).mockResolvedValue({ signed_in: true, pending: false, email: null, error: null });
  vi.mocked(chatGpt.catalog).mockClear().mockResolvedValue(['alpha', 'beta', 'gamma'].map((slug) => ({
    slug, display_name: slug, context_size: 64000, multimodal: true, thinking: true,
  })));
  const onProviderEdit = vi.fn().mockResolvedValue(provider);
  const tree = (models: string[]) => panelTree({
    providers: [{ ...provider, models }], activeProviderId: provider.id, onProviderEdit,
  });
  const initial = render(tree(provider.models));
  await screen.findByRole('button', { name: '重新获取模型' });
  initial.unmount();
  const view = render(tree(provider.models));
  const all = await screen.findByRole('checkbox', { name: '全选模型' });
  expect(all).toBeChecked();
  expect(chatGpt.catalog).not.toHaveBeenCalled();
  expect(screen.getAllByText('alpha')).toHaveLength(1);
  await user.click(screen.getByRole('checkbox', { name: 'alpha' }));
  expect(onProviderEdit).toHaveBeenLastCalledWith(provider.id, { models: ['beta'] });
  view.rerender(tree(['beta']));
  expect(all).toBePartiallyChecked();
  expect(screen.getByRole('switch', { name: 'alpha 思考' })).toBeDisabled();
  await user.click(screen.getByRole('switch', { name: 'beta 思考' }));
  expect(onProviderEdit).toHaveBeenLastCalledWith(provider.id, {
    model_configs: [configs[0], { ...configs[1], thinking: true }],
  });
  await user.click(all);
  expect(onProviderEdit).toHaveBeenLastCalledWith(provider.id, { models: ['alpha', 'beta'] });
  view.rerender(tree(provider.models));
  await user.click(all);
  expect(onProviderEdit).toHaveBeenLastCalledWith(provider.id, { models: [] });
  view.rerender(tree([]));
  expect(all).not.toBeChecked();
  expect(chatGpt.catalog).not.toHaveBeenCalled();
  await user.click(screen.getByRole('button', { name: '重新获取模型' }));
  expect(chatGpt.catalog).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(onProviderEdit).toHaveBeenLastCalledWith(provider.id, {
    models: [],
    model_configs: [...configs, { model_id: 'gamma', context_size: 64000, multimodal: true, thinking: true }],
  }));
  await user.click(screen.getByRole('checkbox', { name: 'alpha' }));
  expect(onProviderEdit).toHaveBeenLastCalledWith(provider.id, { models: ['alpha'] });
  onProviderEdit.mockRejectedValueOnce(new Error('Save failed'));
  const beta = screen.getByRole('checkbox', { name: 'beta' });
  await user.click(beta);
  await waitFor(() => expect(beta).toBeEnabled());
  expect(beta).not.toBeChecked();
});

test('unsaved new-provider draft is restored after the panel unmounts and remounts', async () => {
  const user = userEvent.setup();
  const first = render(panelTree());

  await user.type(screen.getByLabelText(/^名称/), '草稿提供商');
  await user.type(screen.getByLabelText(/^API Key/), 'sk-draft-key');
  await user.type(screen.getByLabelText(/^模型 ID/), 'model-a,model-b');

  first.unmount();
  render(panelTree());

  expect(screen.getByLabelText(/^名称/)).toHaveValue('草稿提供商');
  expect(screen.getByLabelText(/^API Key/)).toHaveValue('sk-draft-key');
  expect(screen.getByLabelText(/^模型 ID/)).toHaveValue('model-a,model-b');
  expect(screen.getByText('model-a')).toBeInTheDocument();
});

test('creating a provider keeps the saved API key in the editor', async () => {
  const user = userEvent.setup();
  const createdProvider: ModelProvider = {
    ...existingProvider,
    id: 'provider-created',
    name: '新提供商',
    masked_api_keys: ['****-key'],
    models: ['model-a'],
  };
  const onProviderAdd = vi.fn().mockResolvedValue(createdProvider);
  const { container } = render(panelTree({ onProviderAdd }));

  await user.type(screen.getByLabelText(/^名称/), '新提供商');
  await user.type(screen.getByLabelText(/^API Key/), 'sk-first-key');
  await user.type(screen.getByLabelText(/^模型 ID/), 'model-a');
  await user.click(within(container.querySelector('.provider-editor')!).getByRole('button', { name: '保存提供商' }));

  await waitFor(() => expect(onProviderAdd).toHaveBeenCalledWith(expect.objectContaining({
    api_keys: ['sk-first-key'],
  })));
  expect(screen.getByText('****-key')).toBeInTheDocument();
});

test('switching providers only discards a new draft after confirmation', async () => {
  const user = userEvent.setup();
  const onProviderChange = vi.fn();
  const view = render(panelTree({ providers: [existingProvider], onProviderChange }));

  await user.type(screen.getByLabelText(/^名称/), '草稿提供商');
  await user.selectOptions(screen.getByLabelText('当前提供商'), 'provider-1');
  expect(onProviderChange).not.toHaveBeenCalled();
  await user.keyboard('{Escape}');
  expect(screen.getByLabelText(/^名称/)).toHaveValue('草稿提供商');
  await user.selectOptions(screen.getByLabelText('当前提供商'), 'provider-1');
  await user.click(await screen.findByRole('button', { name: '舍弃并切换' }));
  expect(onProviderChange).toHaveBeenCalledWith('provider-1');

  view.rerender(panelTree({
    providers: [existingProvider],
    onProviderChange,
    activeProviderId: 'provider-1',
  }));
  await waitFor(() => expect(screen.getByLabelText(/^名称/)).toHaveValue('已有提供商'));

  view.unmount();
  render(panelTree({ providers: [existingProvider], onProviderChange }));

  expect(screen.getByLabelText(/^名称/)).toHaveValue('');
});

test('image providers show image request fields instead of text model pricing', async () => {
  const user = userEvent.setup();
  render(panelTree());

  await user.click(screen.getByRole('button', { name: '选择模板' }));
  await user.click(screen.getByRole('button', { name: /自定义连接/ }));
  const protocol = screen.getByLabelText(/^接口模式/);
  expect(within(protocol).getByRole('group', { name: '聊天接口' })).toBeInTheDocument();
  expect(within(protocol).getByRole('group', { name: '图片接口' })).toBeInTheDocument();
  await user.selectOptions(protocol, 'openai_images');
  await user.type(screen.getByLabelText(/^模型 ID/), 'gpt-image-2');

  const size = screen.getByLabelText('gpt-image-2 尺寸');
  const count = screen.getByLabelText('gpt-image-2 数量');
  expect(size).toBeInTheDocument();
  const quality = screen.getByLabelText('gpt-image-2 质量');
  expect(quality).toBeInTheDocument();
  expect(within(quality).getByRole('option', { name: '超高' })).toBeInTheDocument();
  expect(within(quality).getByRole('option', { name: '最高' })).toBeInTheDocument();
  expect(count).toBeInTheDocument();
  expect(within(count).getByRole('option', { name: '无' })).toBeInTheDocument();
  expect(within(size).getByRole('option', { name: '无' })).toBeInTheDocument();
  expect(within(size).getByRole('option', { name: '自定义' })).toBeInTheDocument();
  await user.selectOptions(size, '');
  await user.selectOptions(count, '');
  expect(size).toHaveValue('');
  expect(count).toHaveValue('');
  const outputFormat = screen.getByLabelText('gpt-image-2 格式');
  expect(outputFormat).toBeInTheDocument();
  expect(within(outputFormat).getByRole('option', { name: 'GIF' })).toBeInTheDocument();
  expect(within(outputFormat).getByRole('option', { name: 'SVG' })).toBeInTheDocument();
  expect(screen.getByLabelText('gpt-image-2 背景')).toBeInTheDocument();
  expect(screen.getByLabelText('gpt-image-2 风格')).not.toBeDisabled();
  expect(screen.getByLabelText('gpt-image-2 响应格式')).not.toBeDisabled();
  expect(screen.getByLabelText('gpt-image-2 编辑精度')).not.toBeDisabled();
  expect(within(screen.getByLabelText('gpt-image-2 背景')).getByRole('option', { name: '透明' })).toBeInTheDocument();
  expect(screen.queryByLabelText('gpt-image-2 上下文')).not.toBeInTheDocument();
  expect(screen.queryByLabelText('gpt-image-2 输入')).not.toBeInTheDocument();
});

test('editing an existing provider persists the latest valid name exactly once', async () => {
  const user = userEvent.setup();
  const onProviderEdit = vi.fn().mockResolvedValue({ ...existingProvider, name: '新名称' });
  const view = render(panelTree({ providers: [existingProvider], activeProviderId: existingProvider.id, onProviderEdit }));
  const input = await screen.findByLabelText(/^名称/);
  expect(input).toHaveValue(existingProvider.name);
  await user.clear(input);
  await user.type(input, '新名称');
  await waitFor(() => expect(onProviderEdit).toHaveBeenCalledWith(existingProvider.id, expect.objectContaining({ name: '新名称' })));
  expect(input).toHaveValue('新名称');
  view.unmount();
  expect(onProviderEdit).toHaveBeenCalledOnce();
});
