import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { beforeEach, expect, test, vi } from 'vitest';

import { readAgentWorkspace } from '../../api';
import type { Agent } from '../../types';
import { I18nProvider, useI18n } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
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
  localStorage.setItem('weiagent-locale', 'zh');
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

test('replaces tool and skill configuration with a notice for image generation interfaces', async () => {
  const user = userEvent.setup();
  const imageAgent: Agent = {
    ...builtinAgent,
    id: 'image-agent',
    name: '画图',
    description: '画图接口，只能文生图和图生成图。',
    model_provider_id: 'image-provider',
    model_id: 'gpt-image-2.5-flare',
  };
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <AgentsPanel
          agents={[imageAgent]}
          providers={[{
            id: 'image-provider',
            provider_type: 'openai_images',
            name: 'hy-image',
            base_url: 'https://example.com',
            has_api_key: true,
            masked_api_keys: ['****'],
            key_strategy: 'failover',
            models: ['gpt-image-2.5-flare'],
            model_configs: [{
              model_id: 'gpt-image-2.5-flare',
              multimodal: false,
              thinking: false,
              context_size: 128000,
              image_options: { size: '1024x1024' },
            }],
            extra_body: {},
            created_at: '2026-01-01T00:00:00Z',
            updated_at: '2026-01-01T00:00:00Z',
          }]}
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

  await user.click(screen.getByRole('tab', { name: '工具权限' }));
  expect(screen.getByText('当前智能体只处理图片')).toBeVisible();
  expect(screen.getByText('纯生图模式')).toBeVisible();
  expect(screen.getByText(/gpt-image-2\.5-flare/)).toBeVisible();
  expect(container.querySelector('.agent-tools-overview')).toBeNull();

  await user.click(screen.getByRole('tab', { name: '技能' }));
  expect(screen.getByText('当前智能体只处理图片')).toBeVisible();
  expect(container.querySelector('.skills-agent-overview')).toBeNull();
});
