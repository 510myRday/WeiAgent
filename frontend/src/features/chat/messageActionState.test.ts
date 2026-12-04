import { describe, expect, test } from 'vitest';

import type { UiMessage, UiMessageItem } from '../../types';
import { getMessageActionState } from './messageActionState';

function userMessage(overrides: Partial<UiMessage> = {}): UiMessageItem {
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

function assistantMessage(overrides: Partial<UiMessage> = {}): UiMessage {
  return {
    id: 'assistant-1',
    agent_id: 'agent-1',
    conversation_id: 'conversation-1',
    role: 'assistant',
    content: '改好了',
    status: 'done',
    created_at: '2026-08-15T00:00:01.000Z',
    clientId: 'assistant-1',
    ...overrides,
  };
}

describe('getMessageActionState', () => {
  test('user bubbles offer copy, edit and retry from themselves', () => {
    const message = userMessage();
    expect(getMessageActionState(message)).toEqual({
      canCopy: true,
      canEdit: true,
      canRetry: true,
      retrySource: message,
    });
  });

  test('image-only user bubbles offer edit and retry', () => {
    const message = userMessage({
      content: '',
      attachments: [{
        id: 'image-1',
        name: 'image.png',
        media_type: 'image/png',
        source_type: 'base64',
        data: 'aW1hZ2U=',
      }],
    });

    expect(getMessageActionState(message)).toMatchObject({
      canCopy: false,
      canEdit: true,
      canRetry: true,
      retrySource: message,
    });
  });

  test('unsaved user bubbles can retry using their client ID', () => {
    const message = userMessage({ id: '' });
    expect(getMessageActionState(message)).toMatchObject({ canEdit: false, canRetry: true, retrySource: message });
    expect(getMessageActionState(userMessage({ content: '  ' })).canRetry).toBe(false);
    expect(getMessageActionState(userMessage({ status: 'streaming' })).canRetry).toBe(false);
  });

  test('assistant bubbles offer copy and retry from the preceding user turn', () => {
    const previousUser = userMessage();
    const state = getMessageActionState(assistantMessage(), previousUser);

    expect(state.canCopy).toBe(true);
    expect(state.canEdit).toBe(false);
    expect(state.canRetry).toBe(true);
    expect(state.retrySource).toBe(previousUser);
  });

  test('assistant retry needs a persisted user turn and a settled answer', () => {
    expect(getMessageActionState(assistantMessage()).canRetry).toBe(false);
    expect(getMessageActionState(assistantMessage(), userMessage({ id: '' })).canRetry).toBe(false);
    const streaming = getMessageActionState(
      assistantMessage({ status: 'streaming' }),
      userMessage(),
    );
    expect(streaming.canRetry).toBe(false);
    expect(streaming.canCopy).toBe(false);
  });

  test('older streaming bubbles become retryable once they are no longer the active turn', () => {
    const state = getMessageActionState(
      assistantMessage({ status: 'streaming' }),
      userMessage(),
      { isActiveStreaming: false },
    );

    expect(state.canCopy).toBe(true);
    expect(state.canRetry).toBe(true);
  });
});
