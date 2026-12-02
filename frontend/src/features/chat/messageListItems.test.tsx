import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, describe, expect, test, vi } from 'vitest';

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
  }: { previousUser?: UiMessageItem; isSending?: boolean; isLastMessage?: boolean } = {},
) {
  const onRestart = vi.fn();
  render(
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
        />
      </FeedbackProvider>
    </I18nProvider>,
  );
  return { onRestart };
}

describe('message action bar', () => {
  test('shows only copy and edit under user bubbles', () => {
    renderMessage(userMessage());

    expect(screen.getByRole('button', { name: '复制' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: '修改' })).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: '重试' })).not.toBeInTheDocument();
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
});
