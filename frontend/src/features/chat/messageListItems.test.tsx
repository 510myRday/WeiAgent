import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, test, vi } from 'vitest';
import type { ReactNode } from 'react';

import type { AppSettings, UiMessageItem } from '../../types';
import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import { MessageListItem } from './messageListItems';

const settings: AppSettings = {
  host: '127.0.0.1',
  port: 8787,
  log_level: 'info',
  avatar_icon: 'bot',
  avatar_color: '#22c55e',
  language: 'zh',
  request_timeout_seconds: 60,
  request_retry_attempts: 3,
  context_compress_threshold_percent: 80,
  goal_loop_iterations: 10000,
  llm_log_enabled: false,
  conversation_title_provider_id: null,
  conversation_title_model_id: null,
};

beforeEach(() => {
  localStorage.setItem('weiagent-locale', 'zh');
});

function userMessage(overrides: Partial<UiMessageItem> = {}): UiMessageItem {
  return {
    id: 'user-1',
    agent_id: 'agent-1',
    conversation_id: 'conversation-1',
    role: 'user',
    content: '帮我改一下代码',
    status: 'done',
    created_at: '2026-08-15T00:00:00.000Z',
    clientId: 'user-1',
    ...overrides,
  };
}

function assistantMessage(overrides: Partial<UiMessageItem> = {}): UiMessageItem {
  return {
    id: 'assistant-1',
    agent_id: 'agent-1',
    conversation_id: 'conversation-1',
    role: 'assistant',
    content: '已经改好了',
    status: 'done',
    created_at: '2026-08-15T00:00:01.000Z',
    clientId: 'assistant-1',
    ...overrides,
  };
}

function renderMessage(
  item: UiMessageItem,
  {
    previousUser,
    isSending = false,
    isLastMessage = true,
    trailingContent,
  }: { previousUser?: UiMessageItem; isSending?: boolean; isLastMessage?: boolean; trailingContent?: ReactNode } = {},
) {
  const onRestart = vi.fn();
  const result = render(
    <I18nProvider>
      <FeedbackProvider>
        <MessageListItem
          item={item}
          previousUser={previousUser}
          activeAgent={undefined}
          settings={settings}
          isSending={isSending}
          isLastMessage={isLastMessage}
          retryStatus={null}
          runPhase="idle"
          supportsImages
          supportsImageMasks={false}
          onRestart={onRestart}
          onEditImage={vi.fn()}
          onApproveToolCall={vi.fn()}
          mcpServers={[]}
          planModeEvent={null}
          planModePending={false}
          planModeAnswersByCallId={{}}
          onPlanModeAnswer={vi.fn()}
          onPlanModeExecute={vi.fn()}
          onPlanModeRevise={vi.fn()}
          formatTimelineTime={(value) => value}
          trailingContent={trailingContent}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );
  return { onRestart, ...result };
}

test('includes the final tool after reasoning and text in the original tool group', () => {
  const { container } = renderMessage(assistantMessage({
    blocks: [
      { type: 'tool', tool: { call_id: '1', name: 'web_search', arguments: {}, status: 'completed' } },
      { type: 'tool', tool: { call_id: '2', name: 'web_extract', arguments: {}, status: 'error' } },
      { type: 'reasoning', content: '检查结果' },
      { type: 'text', content: '正在收尾' },
      { type: 'tool', tool: { call_id: '3', name: 'task_planning', arguments: {}, status: 'completed' } },
      { type: 'text', content: '已经改好了' },
    ],
  }));

  const group = container.querySelector('.message-tool-group')!;
  expect(group.querySelector('.message-tool-group__count')).toHaveTextContent('3');
  expect(group.querySelector('.message-tool-group__meta')).toHaveTextContent('2 个成功，1 个失败');
  expect(group.nextElementSibling).toHaveClass('message-reasoning');
  expect(container.querySelector('.message-bubble > .message-tool')).toBeNull();
  fireEvent.click(group.querySelector('button')!);
  expect(Array.from(group.querySelectorAll('.message-tool__name-label'), (node) => node.textContent))
    .toEqual(['web_search', 'web_extract', 'task_planning']);
});

test('keeps the final running tool accessible in the expanded group', () => {
  const { container } = renderMessage(assistantMessage({
    content: '',
    status: 'streaming',
    blocks: [
      { type: 'tool', tool: { call_id: '1', name: 'web_search', arguments: {}, status: 'completed' } },
      { type: 'reasoning', content: '检查结果' },
      { type: 'tool', tool: { call_id: '2', name: 'task_planning', arguments: {}, status: 'running' } },
    ],
  }));

  expect(container.querySelector('.message-tool-group__toggle')).toHaveAttribute('aria-expanded', 'true');
  expect(container.querySelector('.message-tool-group .message-tool.is-active')).toHaveTextContent('task_planning');
});

test('keeps an approved plan structured after execution', () => {
  const plan = {
    status: 'ready',
    plan: {
      title: '重写智能体简介',
      summary: '第一段说明\n第二段说明',
      steps: ['备份当前配置', '逐个修改简介'],
      assumptions: [],
    },
  };
  const { container } = renderMessage(assistantMessage({
    content: '',
    blocks: [{
      type: 'tool',
      tool: {
        call_id: 'plan-1',
        name: 'plan_mode_interaction',
        arguments: plan,
        status: 'completed',
        result: {
          runtime: 'builtin_plan_mode',
          structured_content: plan,
        },
      },
    }],
  }));

  const history = container.querySelector('.plan-mode-history__ready');
  expect(history).not.toBeNull();
  expect(history?.querySelector('.plan-mode-card__heading svg')).toBeInTheDocument();
  expect(history?.querySelector('.plan-mode-card__question')?.textContent).toBe('第一段说明\n第二段说明');
  expect(Array.from(history?.querySelectorAll('.plan-mode-card__steps li') ?? []).map((item) => item.textContent)).toEqual([
    '备份当前配置',
    '逐个修改简介',
  ]);
});

describe('message action bar', () => {
  test('shows copy, edit and retry under user bubbles', () => {
    renderMessage(userMessage());

    expect(screen.getByRole('button', { name: '复制' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '修改' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '重试' })).toBeInTheDocument();
  });

  test('retrying a user bubble preserves its content, attachments and shortcuts', () => {
    const prompt = userMessage({
      content: '请优先帮我使用「设计」技能。\n\n画个图',
      attachments: [{ id: 'image-1', name: 'image.png', media_type: 'image/png', source_type: 'base64', data: 'aW1hZ2U=' }],
      shortcut_actions: [{ kind: 'skill', id: 'design', name: '设计' }],
    });
    const { onRestart } = renderMessage(prompt, { previousUser: userMessage({ id: 'older-user' }) });
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    expect(onRestart).toHaveBeenCalledWith(prompt.id, prompt.content, prompt.attachments, prompt.shortcut_actions);
  });

  test('retrying an unsaved user bubble uses its client ID', () => {
    const prompt = userMessage({ id: '', clientId: 'unsaved-user' });
    const { onRestart } = renderMessage(prompt);
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    expect(onRestart).toHaveBeenCalledWith(prompt.clientId, prompt.content, undefined, []);
  });

  test('disables user retry while a request is running', () => {
    const { onRestart } = renderMessage(userMessage(), { isSending: true });
    const retry = screen.getByRole('button', { name: '重试' });
    expect(retry).toBeDisabled();
    fireEvent.click(retry);
    expect(onRestart).not.toHaveBeenCalled();
  });

  test('shows copy and retry under assistant bubbles', () => {
    renderMessage(assistantMessage(), { previousUser: userMessage() });

    expect(screen.getByRole('button', { name: '复制' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '重试' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '修改' })).not.toBeInTheDocument();
  });

  test('retrying an assistant bubble restarts from its preceding user turn', () => {
    const prompt = userMessage();
    const { onRestart } = renderMessage(assistantMessage(), { previousUser: prompt });

    fireEvent.click(screen.getByRole('button', { name: '重试' }));

    expect(onRestart).toHaveBeenCalledWith(prompt.id, prompt.content, undefined, []);
  });

  test('offers retry on an older streaming bubble once a newer turn exists', () => {
    renderMessage(assistantMessage({ status: 'streaming' }), {
      previousUser: userMessage(),
      isLastMessage: false,
    });

    expect(screen.getByRole('button', { name: '重试' })).toBeInTheDocument();
  });

  test('hides retry while the assistant turn is still streaming', () => {
    renderMessage(assistantMessage({ status: 'streaming' }), {
      previousUser: userMessage(),
      isSending: true,
    });

    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument();
  });

  test('renders delegated task cards inside the message body so they share the bubble width', () => {
    const { container } = renderMessage(assistantMessage(), {
      trailingContent: <div className="group-timeline-task">Delegated task</div>,
    });

    const body = container.querySelector('.message-body');
    const task = container.querySelector('.group-timeline-task');
    expect(body).not.toBeNull();
    expect(task).not.toBeNull();
    expect(task?.parentElement).toHaveClass('message-body-trailing');
    expect(task?.parentElement?.parentElement).toBe(body);
  });
});
