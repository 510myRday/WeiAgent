import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { beforeEach, expect, test, vi } from 'vitest';

import { readAgentWorkspace } from '../../api';
import type { Agent } from '../../types';
import { I18nProvider, useI18n } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import { WorkspaceNavigationContext } from '../../components/layout/WorkspaceNavigation';
import { AgentsPanel } from './AgentsPanel';

vi.mock('../../api', () => ({
  readAgentWorkspace: vi.fn().mockResolvedValue({
    personality: '',
    memory: '',
    instructions: '',
  }),
}));

const builtinAgent: Agent = {
  id: 'builtin-wei-sir',
  name: 'Wei Sir',
  description: '负责统筹任务、协调各智能体并推进复杂工作。',
  model_provider_id: 'provider-1',
  model_id: 'model-1',
  avatar_icon: 'bot',
  avatar_color: '#07c160',
  is_builtin: true,
  created_at: '2026-01-01T00:00:00Z',
  updated_at: '2026-01-01T00:00:00Z',
};

function LocaleSwitch() {
  const { setLocale } = useI18n();
  return (
    <button type="button" onClick={() => setLocale('en')}>
      English
    </button>
  );
}

beforeEach(() => {
  sessionStorage.clear();
  localStorage.setItem('weiagent-locale', 'zh');
});

test('creating an agent retains input when visiting provider setup and returning', async () => {
  const props = { agents: [builtinAgent], providers: [], activeAgentId: '', isLoadingAgents: false, onAgentChange: vi.fn(), onAgentAdd: vi.fn(), onAgentProfileSave: vi.fn(), onAgentRemove: vi.fn(), onOpenProviderSettings: vi.fn(), onOpenMain: vi.fn(), onBackToList: vi.fn() };
  const view = () => <I18nProvider><FeedbackProvider><AgentsPanel {...props} /></FeedbackProvider></I18nProvider>;
  const first = render(view());
  fireEvent.change(screen.getByRole('textbox', { name: /名称/ }), { target: { value: '研究助手' } });
  fireEvent.change(screen.getByRole('textbox', { name: /简介/ }), { target: { value: '保留这份用途说明' } });
  fireEvent.click(screen.getByRole('button', { name: /配置模型服务/ }));
  expect(props.onOpenProviderSettings).toHaveBeenCalledOnce();
  first.unmount();
  render(view());
  expect(screen.getByRole('textbox', { name: /名称/ })).toHaveValue('研究助手');
  expect(screen.getByRole('textbox', { name: /简介/ })).toHaveValue('保留这份用途说明');
});

test('starts a new agent with a random avatar and color', async () => {
  const user = userEvent.setup();
  const random = vi.spyOn(Math, 'random').mockReturnValue(0);
  try {
    render(
      <I18nProvider>
        <FeedbackProvider>
          <AgentsPanel
            agents={[builtinAgent]}
            providers={[{
              id: 'provider-1',
              provider_type: 'openai_compatible',
              name: 'Provider',
              base_url: 'https://example.com',
              has_api_key: true,
              masked_api_keys: ['****'],
              key_strategy: 'failover',
              models: ['model-1'],
              model_configs: [],
              extra_body: {},
              created_at: '2026-01-01T00:00:00Z',
              updated_at: '2026-01-01T00:00:00Z',
            }]}
            activeAgentId=""
            isLoadingAgents={false}
            onAgentChange={() => {}}
            onAgentAdd={vi.fn()}
            onAgentProfileSave={vi.fn()}
            onAgentRemove={vi.fn()}
            onOpenProviderSettings={() => {}}
            onOpenMain={() => {}}
            onBackToList={() => {}}
          />
        </FeedbackProvider>
      </I18nProvider>,
    );

    await user.click(screen.getByRole('button', { name: '选择头像样式' }));

    expect(screen.getByLabelText('自定义颜色')).toHaveValue('#b12f2f');
    expect(screen.getByRole('button', { name: '经典机器人' })).toHaveClass('active');
  } finally {
    random.mockRestore();
  }
});

test('built-in agent fields follow the current locale without changing the stored values', async () => {
  const user = userEvent.setup();
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <LocaleSwitch />
        <AgentsPanel
          agents={[builtinAgent]}
          providers={[{
            id: 'provider-1',
            provider_type: 'openai_compatible',
            name: 'Provider',
            base_url: 'https://example.com',
            has_api_key: true,
            masked_api_keys: ['****'],
            key_strategy: 'failover',
            models: ['model-1'],
            model_configs: [],
            extra_body: {},
            created_at: '2026-01-01T00:00:00Z',
            updated_at: '2026-01-01T00:00:00Z',
          }]}
          activeAgentId={builtinAgent.id}
          isLoadingAgents={false}
          onAgentChange={() => {}}
          onAgentAdd={vi.fn()}
          onAgentProfileSave={vi.fn()}
          onAgentRemove={vi.fn()}
          onOpenProviderSettings={() => {}}
          onOpenMain={() => {}}
          onBackToList={() => {}}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const nameInput = container.querySelector<HTMLInputElement>('#agent-name');
  const descriptionInput = container.querySelector<HTMLTextAreaElement>('#agent-description');

  expect(nameInput).toHaveValue('喂先生');
  expect(descriptionInput).toHaveValue('负责统筹任务、协调各智能体并推进复杂工作。');

  await user.click(screen.getByRole('button', { name: 'English' }));

  expect(nameInput).toHaveValue('Wei Sir');
  expect(descriptionInput).toHaveValue(
    'Coordinates tasks, delegates work, and drives complex jobs to completion.',
  );
});

test('uses one contextual primary action and only shows save feedback while work is active', async () => {
  const onStartChat = vi.fn();
  const onReturn = vi.fn();
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <WorkspaceNavigationContext.Provider value={{ label: '返回群聊继续', destination: 'groups', onReturn }}>
          <AgentsPanel
            agents={[builtinAgent]}
            providers={[]}
            activeAgentId={builtinAgent.id}
            isLoadingAgents={false}
            onAgentChange={vi.fn()}
            onAgentAdd={vi.fn()}
            onAgentProfileSave={vi.fn()}
            onAgentRemove={vi.fn()}
            onOpenProviderSettings={vi.fn()}
            onStartChat={onStartChat}
            onOpenMain={vi.fn()}
            onBackToList={vi.fn()}
          />
        </WorkspaceNavigationContext.Provider>
      </FeedbackProvider>
    </I18nProvider>,
  );

  await waitFor(() => expect(screen.queryByText('等待自动保存')).not.toBeInTheDocument());
  expect(screen.queryByText('自动保存')).not.toBeInTheDocument();
  expect(screen.queryByText('返回群聊继续')).not.toBeInTheDocument();

  const returnButton = screen.getByRole('button', { name: '返回会话' });
  fireEvent.click(returnButton);
  expect(onReturn).toHaveBeenCalledOnce();
  expect(onStartChat).not.toHaveBeenCalled();

  fireEvent.change(container.querySelector('#agent-name') as HTMLInputElement, { target: { value: '新的名称' } });
  const pendingStatus = await screen.findByText('等待自动保存');
  expect(pendingStatus.nextElementSibling).toBe(returnButton);
});

test('uses start conversation when the agent page has no conversation to return to', async () => {
  const onStartChat = vi.fn();
  render(
    <I18nProvider>
      <FeedbackProvider>
        <AgentsPanel
          agents={[builtinAgent]}
          providers={[]}
          activeAgentId={builtinAgent.id}
          isLoadingAgents={false}
          onAgentChange={vi.fn()}
          onAgentAdd={vi.fn()}
          onAgentProfileSave={vi.fn()}
          onAgentRemove={vi.fn()}
          onOpenProviderSettings={vi.fn()}
          onStartChat={onStartChat}
          onOpenMain={vi.fn()}
          onBackToList={vi.fn()}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );

  await waitFor(() => expect(screen.queryByText('等待自动保存')).not.toBeInTheDocument());
  fireEvent.click(screen.getByRole('button', { name: '开始会话' }));
  expect(onStartChat).toHaveBeenCalledWith(builtinAgent.id);
});

test('keeps the workspace editor focused when saving updates the agent list', async () => {
  const user = userEvent.setup();
  vi.mocked(readAgentWorkspace)
    .mockReset()
    .mockResolvedValueOnce({ personality: '', memory: '', instructions: '' })
    .mockResolvedValueOnce({ personality: 'server reload', memory: '', instructions: '' });
  const onAgentProfileSave = vi.fn().mockResolvedValue({ agent: builtinAgent, workspace: {
    personality: '',
    memory: '',
    instructions: '',
  } });

  function Harness() {
    const [agent, setAgent] = useState(builtinAgent);

    return (
      <I18nProvider>
        <FeedbackProvider>
          <AgentsPanel
            agents={[agent]}
            providers={[{
              id: 'provider-1',
              provider_type: 'openai_compatible',
              name: 'Provider',
              base_url: 'https://example.com',
              has_api_key: true,
              masked_api_keys: ['****'],
              key_strategy: 'failover',
              models: ['model-1'],
              model_configs: [],
              extra_body: {},
              created_at: '2026-01-01T00:00:00Z',
              updated_at: '2026-01-01T00:00:00Z',
            }]}
            activeAgentId={agent.id}
            isLoadingAgents={false}
            onAgentChange={() => {}}
            onAgentAdd={vi.fn()}
            onAgentProfileSave={async (...args) => {
              const result = await onAgentProfileSave(...args);
              setAgent({ ...agent, updated_at: '2026-08-11T00:00:00Z' });
              return result;
            }}
            onAgentRemove={vi.fn()}
            onOpenProviderSettings={() => {}}
            onOpenMain={() => {}}
            onBackToList={() => {}}
          />
        </FeedbackProvider>
      </I18nProvider>
    );
  }

  render(<Harness />);

  await user.click(screen.getByRole('tab', { name: /人格与指令|Personality & instructions/ }));
  const personality = await screen.findByRole('textbox', { name: /个性 \/ 人设|Personality/ });
  await user.click(personality);
  await user.type(personality, ' keep editing');

  expect(personality).toHaveFocus();
  await waitFor(() => expect(onAgentProfileSave).toHaveBeenCalledTimes(1), { timeout: 2000 });
  expect(personality).toHaveValue(' keep editing');
  expect(personality).toHaveFocus();
});

test('never offers an image provider as an agent chat model', async () => {
  const imageAgent: Agent = {
    ...builtinAgent,
    model_provider_id: 'chat-provider',
    model_id: 'chat-model',
  };
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <AgentsPanel
          agents={[imageAgent]}
          providers={[
            {
              id: 'chat-provider',
              provider_type: 'openai_compatible',
              name: 'chat-provider',
              base_url: 'https://example.com/v1',
              has_api_key: true,
              masked_api_keys: ['****'],
              key_strategy: 'failover',
              models: ['chat-model'],
              model_configs: [],
              extra_body: {},
              created_at: '2026-01-01T00:00:00Z',
              updated_at: '2026-01-01T00:00:00Z',
            },
            {
              id: 'image-provider',
              provider_type: 'openai_images',
              name: 'hy-image',
              base_url: 'https://example.com',
              has_api_key: true,
              masked_api_keys: ['****'],
              key_strategy: 'failover',
              models: ['gpt-image-2.5-flare'],
              model_configs: [],
              extra_body: {},
              created_at: '2026-01-01T00:00:00Z',
              updated_at: '2026-01-01T00:00:00Z',
            },
          ]}
          activeAgentId={imageAgent.id}
          isLoadingAgents={false}
          onAgentChange={() => {}}
          onAgentAdd={vi.fn()}
          onAgentProfileSave={vi.fn()}
          onAgentRemove={vi.fn()}
          onOpenProviderSettings={() => {}}
          onOpenMain={() => {}}
          onBackToList={() => {}}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const providerSelect = container.querySelector<HTMLSelectElement>('#agent-provider');
  expect(providerSelect).not.toBeNull();
  const optionLabels = Array.from(providerSelect!.options).map((option) => option.textContent);
  expect(optionLabels).toContain('chat-provider');
  expect(optionLabels).not.toContain('hy-image');
});
