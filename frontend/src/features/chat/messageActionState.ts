import type { UiMessage, UiMessageItem } from '../../types';

export type MessageActionState = {
  canCopy: boolean;
  canEdit: boolean;
  canRetry: boolean;
  /** The user turn to restart, including an unsaved user bubble. */
  retrySource?: UiMessage;
};

/**
 * Mirrors the per-bubble action bar:
 * - user bubbles: copy + edit + retry
 * - assistant bubbles: copy + retry (restart from the preceding user turn)
 */
export function getMessageActionState(
  message: UiMessage,
  previousUser?: UiMessageItem,
  { isActiveStreaming = message.status === 'streaming' }: { isActiveStreaming?: boolean } = {},
): MessageActionState {
  const isUser = message.role === 'user';
  const isAssistant = message.role === 'assistant';
  const isStable = !isActiveStreaming;
  const source = isUser ? message : previousUser;
  const retrySource = (isUser || isAssistant)
    && isStable
    && source?.role === 'user'
    && Boolean(source.id || (isUser && source.clientId))
    && Boolean(source.content.trim() || source.attachments?.length)
    ? source
    : undefined;

  return {
    // Keep the action bar out of the live bubble until the turn settles so
    // streamed layout changes do not make the list jump.
    canCopy: !isActiveStreaming && Boolean(message.content),
    canEdit: isUser && Boolean(message.id) && isStable,
    canRetry: Boolean(retrySource),
    retrySource,
  };
}
