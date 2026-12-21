import {
  memo,
  useLayoutEffect,
  useRef,
  useState,
  type FormEvent,
  type KeyboardEvent,
  type ReactNode,
  type SyntheticEvent,
} from 'react';
import {
  Bot,
  Check,
  Copy,
  Download,
  LoaderCircle,
  Maximize2,
  Paperclip,
  Pencil,
  RotateCcw,
  Scan,
  Send,
  X,
} from 'lucide-react';

import type {
  Agent,
  AgentRunPhase,
  AssistantBlock,
  AppSettings,
  ImageAttachment,
  ToolCallState,
  UiMessage,
  UiMessageItem,
} from '../../types';
import type { McpServer } from '../../toolTypes';
import { AvatarBadge } from '../../components/AvatarPicker';
import { agentDisplayName } from '../../components/AgentListItem';
import { Dialog, useFeedback } from '../../components/ui';
import { useClipboard } from '../../hooks/useClipboard';
import { useI18n } from '../../i18n';
import { MarkdownContent } from './MarkdownContent';
import { StreamingMarkdown } from './StreamingMarkdown';
import {
  MAX_IMAGE_COUNT,
  attachmentImageUrl,
  downloadImageAttachment,
  removeAttachment,
  toggleAttachmentMask,
} from './imageAttachments';
import { useImageAttachments } from './useImageAttachments';
import { AttachmentImage } from './AttachmentImage';
import { ReasoningDisclosure } from './ReasoningDisclosure';
import { ToolDisclosure } from './ToolDisclosure';
import { ToolCallGroup } from './ToolCallGroup';
import { classifyRetryReason } from './retryReason';
import { getMessageActionState } from './messageActionState';
import { userErrorMessage } from '../../utils/userError';
import { parsePlanModeInteraction, stripPlanModeProtocol } from './planModeProtocol';
import type { PlanModeEvent } from './planModeProtocol';
import { PlanModeCard, PlanModeLoadingCard, PlanModeReadyDetails } from './PlanModeCard';

const MAX_MESSAGE_IMAGE_EDGE = 360;

type MessageShortcutAction = NonNullable<UiMessage['shortcut_actions']>[number];

type ShortcutPresentation = {
  actions: MessageShortcutAction[];
  content: string;
};

function shortcutPrefixLines(action: MessageShortcutAction) {
  if (action.kind === 'skill') {
    return [
      `请优先帮我使用「${action.name}」技能。`,
      `Please prioritize using the “${action.name}” skill.`,
    ];
  }
  if (action.kind === 'mcp') {
    return [
      `请优先帮我使用「${action.name}」MCP 服务。`,
      `Please prioritize using the “${action.name}” MCP service.`,
    ];
  }
  return [
    `请优先帮我使用「${action.name}」工具。`,
    `Please prioritize using the “${action.name}” tool.`,
  ];
}

function parseShortcutPrefix(line: string, index: number): MessageShortcutAction | null {
  const chineseMatch = line.match(/^请优先帮我使用「(.+?)」(MCP 服务|技能|工具)。$/);
  if (chineseMatch) {
    const kind = chineseMatch[2] === 'MCP 服务'
      ? 'mcp'
      : chineseMatch[2] === '技能' ? 'skill' : 'builtin_tool';
    return {
      kind,
      id: `legacy-${kind}-${index}`,
      name: chineseMatch[1],
    };
  }

  const englishMatch = line.match(/^Please prioritize using the [“"](.+?)[”"] (MCP service|skill|tool)\.$/i);
  if (!englishMatch) return null;
  const kind = englishMatch[2].toLowerCase() === 'mcp service'
    ? 'mcp'
    : englishMatch[2].toLowerCase() === 'skill' ? 'skill' : 'builtin_tool';
  return {
    kind,
    id: `legacy-${kind}-${index}`,
    name: englishMatch[1],
  };
}

function stripShortcutPrefix(content: string, actions: MessageShortcutAction[]) {
  const lines = content.split('\n');
  let index = 0;
  for (const action of actions) {
    if (!shortcutPrefixLines(action).includes(lines[index] ?? '')) return null;
    index += 1;
  }
  if (lines[index] === '') index += 1;
  return lines.slice(index).join('\n');
}

function shortcutPresentation(message: UiMessage): ShortcutPresentation {
  const actions = message.shortcut_actions ?? [];
  if (message.role !== 'user') return { actions: [], content: message.content };

  if (actions.length > 0) {
    const strippedContent = stripShortcutPrefix(message.content, actions);
    if (strippedContent !== null) return { actions, content: strippedContent };
  }

  const lines = message.content.split('\n');
  const parsedActions: MessageShortcutAction[] = [];
  while (parsedActions.length < lines.length) {
    const action = parseShortcutPrefix(lines[parsedActions.length], parsedActions.length);
    if (!action) break;
    parsedActions.push(action);
  }
  if (parsedActions.length === 0) return { actions: [], content: message.content };

  const strippedContent = stripShortcutPrefix(message.content, parsedActions);
  return strippedContent === null
    ? { actions: [], content: message.content }
    : { actions: parsedActions, content: strippedContent };
}

type MessageImageDisplaySize = {
  width: number;
  height: number;
};

type RetryStatus = {
  attempt: number;
  maxAttempts: number;
  reason: string;
};

type MessageBlockRow =
  | { type: 'reasoning'; block: Extract<AssistantBlock, { type: 'reasoning' }>; sourceIndex: number }
  | { type: 'text'; block: Extract<AssistantBlock, { type: 'text' }>; sourceIndex: number }
  | { type: 'plan'; tool: ToolCallState; sourceIndex: number }
  | { type: 'tool'; block: Extract<AssistantBlock, { type: 'tool' }>; sourceIndex: number }
  | { type: 'tool-group'; tools: ToolCallState[]; sourceIndex: number };

function groupToolBlocks(blocks: AssistantBlock[]): MessageBlockRow[] {
  const rows: MessageBlockRow[] = [];
  let index = 0;
  while (index < blocks.length) {
    const block = blocks[index];
    if (block.type === 'tool' && block.tool.name === 'plan_mode_interaction') {
      rows.push({ type: 'plan', tool: block.tool, sourceIndex: index });
      index += 1;
      continue;
    }
    if (block.type === 'tool') {
      const tools: ToolCallState[] = [block.tool];
      let nextIndex = index + 1;
      while (nextIndex < blocks.length) {
        const nextBlock = blocks[nextIndex];
        if (nextBlock.type !== 'tool' || nextBlock.tool.name === 'plan_mode_interaction') break;
        tools.push(nextBlock.tool);
        nextIndex += 1;
      }
      rows.push(tools.length > 1
        ? { type: 'tool-group', tools, sourceIndex: index }
        : { type: 'tool', block, sourceIndex: index });
      index = nextIndex;
      continue;
    }
    if (block.type === 'reasoning') rows.push({ type: 'reasoning', block, sourceIndex: index });
    if (block.type === 'text') rows.push({ type: 'text', block, sourceIndex: index });
    index += 1;
  }
  return rows;
}

type MessageActions = {
  onRestart: (
    messageId: string,
    content: string,
    attachments?: ImageAttachment[],
    shortcutActions?: MessageShortcutAction[],
  ) => void;
  onEditImage: (attachment: ImageAttachment) => void;
  onApproveToolCall: (
    approvalId: string,
    agentId: string,
    decision: 'approve' | 'reject' | 'always_approve',
  ) => Promise<void>;
};

export const MessageListItem = memo(function MessageListItem({
  item,
  previous,
  previousUser,
  activeAgent,
  settings,
  isSending,
  isLastMessage,
  retryStatus,
  runPhase,
  supportsImages,
  supportsImageMasks,
  onRestart,
  onEditImage,
  onApproveToolCall,
  mcpServers,
  planModeEvent,
  planModePending,
  planModeAnswersByCallId,
  onPlanModeAnswer,
  onPlanModeExecute,
  onPlanModeRevise,
  formatTimelineTime,
  trailingContent,
}: {
  item: UiMessageItem;
  previous?: UiMessageItem;
  previousUser?: UiMessageItem;
  activeAgent?: Agent;
  settings: AppSettings;
  isSending: boolean;
  isLastMessage: boolean;
  retryStatus: RetryStatus | null;
  runPhase: AgentRunPhase;
  supportsImages: boolean;
  supportsImageMasks: boolean;
  onRestart: MessageActions['onRestart'];
  onEditImage: MessageActions['onEditImage'];
  onApproveToolCall: MessageActions['onApproveToolCall'];
  mcpServers: McpServer[];
  planModeEvent: PlanModeEvent | null;
  planModePending: boolean;
  planModeAnswersByCallId: Record<string, string>;
  onPlanModeAnswer: (answer: string) => void;
  onPlanModeExecute: () => void;
  onPlanModeRevise: () => void;
  formatTimelineTime: (value: string) => string;
  trailingContent?: ReactNode;
}) {
  const { t, locale } = useI18n();
  if (item.role === 'user' && (
    item.content.trimStart().startsWith('计划问题回答：')
    || item.content.trimStart().startsWith('计划执行确认：')
  )) return null;
  if (item.system_event?.type === 'context_compacted') {
    const label = item.system_event.source === 'manual'
      ? t('chat.contextCompactedManual')
      : t('chat.contextCompactedAutomatic');
    return (
      <ContextCompactedSeparator
        label={label}
        stats={t('chat.contextCompactedStats', {
          before: formatTokenCount(item.system_event.before_tokens, locale),
          after: formatTokenCount(item.system_event.after_tokens, locale),
        })}
        timestamp={formatTimelineTime(item.system_event.created_at)}
      />
    );
  }
  return (
    <MessageRow
      message={item}
      previousUser={previousUser}
      isLastMessage={isLastMessage}
      showTimeSeparator={shouldShowTimeSeparator(item, previous)}
      timeSeparatorLabel={formatTimelineTime(item.created_at)}
      participantName={item.role === 'user' ? t('chat.you') : activeAgent ? agentDisplayName(activeAgent, t) : t('chat.assistant')}
      agent={activeAgent}
      settings={settings}
      failedLabel={t('chat.failed')}
      actionsDisabled={isSending}
      retryStatus={isLastMessage && item.role === 'assistant' ? retryStatus : null}
      runPhase={runPhase}
      supportsImages={supportsImages}
      supportsImageMasks={supportsImageMasks}
      onRestart={onRestart}
      onEditImage={onEditImage}
      onApproveToolCall={onApproveToolCall}
      mcpServers={mcpServers}
      planModeEvent={planModeEvent}
      planModePending={planModePending}
      planModeAnswersByCallId={planModeAnswersByCallId}
      onPlanModeAnswer={onPlanModeAnswer}
      onPlanModeExecute={onPlanModeExecute}
      onPlanModeRevise={onPlanModeRevise}
      trailingContent={trailingContent}
    />
  );
});

function ContextCompactedSeparator({
  label,
  stats,
  timestamp,
}: {
  label: string;
  stats: string;
  timestamp: string;
}) {
  return (
    <div className="context-compacted-separator" role="status">
      <span className="context-compacted-separator__line" aria-hidden="true" />
      <span className="context-compacted-separator__content">
        <strong>{label}</strong>
        <span>{stats}</span>
        <time>{timestamp}</time>
      </span>
      <span className="context-compacted-separator__line" aria-hidden="true" />
    </div>
  );
}

function formatTokenCount(value: number, locale: string): string {
  return new Intl.NumberFormat(locale === 'zh' ? 'zh-CN' : 'en-US', { notation: 'compact', maximumFractionDigits: 1 }).format(value);
}

export function shouldShowAgentWaitingBubble(
  messages: UiMessageItem[],
  isSending: boolean,
  runPhase: AgentRunPhase,
  retryStatus: { attempt: number; maxAttempts: number; reason: string } | null,
): boolean {
  if (!isSending) return false;
  const last = messages[messages.length - 1];
  if (retryStatus) {
    // Retry details belong to the active assistant bubble. Context compaction
    // is the exception: it owns a separate waiting state for the whole request.
    return runPhase === 'compacting_context' || !last || last.role !== 'assistant';
  }
  if (runPhase === 'waiting_for_approval') return false;

  if (!last) return true;
  if (last.role === 'assistant') {
    const tools = (last.blocks ?? [])
      .filter((block): block is Extract<NonNullable<UiMessage['blocks']>[number], { type: 'tool' }> => block.type === 'tool')
      .map((block) => block.tool);
    if (tools.some((tool) => tool.status === 'pending_approval')) return false;
    if (last.status === 'streaming') return false;
    if (tools.some((tool) => tool.status === 'running')) return true;
    return runPhase === 'executing_tool';
  }
  return true;
}

export function isActiveStreamingMessage(
  message: Pick<UiMessage, 'status'>,
  isLastMessage: boolean,
  runPhase: AgentRunPhase = 'waiting_for_model',
): boolean {
  return isLastMessage && message.status === 'streaming' && runPhase !== 'compacting_context';
}

export function WaitingBubble({
  agent,
  settings,
  retryStatus,
  runPhase,
}: {
  agent?: Agent;
  settings: AppSettings;
  retryStatus: RetryStatus | null;
  runPhase: AgentRunPhase;
}) {
  const { t } = useI18n();
  // Compaction owns the waiting bubble for the whole summary request,
  // including any retries inside that request.
  const isCompacting = runPhase === 'compacting_context';
  const isRetrying = Boolean(retryStatus) && !isCompacting;
  const retryKind = retryStatus ? classifyRetryReason(retryStatus.reason) : null;
  const label = isCompacting
    ? t('chat.compactingContext')
    : isRetrying && retryStatus
      ? t(`chat.retryingByReason.${retryKind}`)
      : t('chat.sending');
  return (
    <article
      className={`message-row assistant is-streaming is-waiting${isRetrying ? ' is-retrying' : ''}`}
      aria-live="polite"
    >
      <MessageAvatar agent={agent} settings={settings} isUser={false} />
      <div className="message-body">
        <div className="message-meta">
          <strong>{agent ? agentDisplayName(agent, t) : t('chat.assistant')}</strong>
        </div>
        <div className="message-bubble">
          {isRetrying && retryStatus ? (
            <RetryStatusIndicator retryStatus={retryStatus} />
          ) : (
            <TypingIndicator label={label} />
          )}
        </div>
      </div>
    </article>
  );
}

const MessageRow = memo(function MessageRow({
  message,
  previousUser,
  isLastMessage,
  showTimeSeparator,
  timeSeparatorLabel,
  participantName,
  agent,
  settings,
  failedLabel,
  actionsDisabled,
  retryStatus,
  runPhase,
  supportsImages,
  supportsImageMasks,
  onRestart,
  onEditImage,
  onApproveToolCall,
  mcpServers,
  planModeEvent,
  planModePending,
  planModeAnswersByCallId,
  onPlanModeAnswer,
  onPlanModeExecute,
  onPlanModeRevise,
  trailingContent,
}: {
  message: UiMessage;
  previousUser?: UiMessageItem;
  isLastMessage: boolean;
  showTimeSeparator: boolean;
  timeSeparatorLabel: string;
  participantName: string;
  agent?: Agent;
  settings: AppSettings;
  failedLabel: string;
  actionsDisabled: boolean;
  retryStatus: RetryStatus | null;
  runPhase: AgentRunPhase;
  supportsImages: boolean;
  supportsImageMasks: boolean;
  onRestart: MessageActions['onRestart'];
  onEditImage: MessageActions['onEditImage'];
  onApproveToolCall: MessageActions['onApproveToolCall'];
  mcpServers: McpServer[];
  planModeEvent: PlanModeEvent | null;
  planModePending: boolean;
  planModeAnswersByCallId: Record<string, string>;
  onPlanModeAnswer: (answer: string) => void;
  onPlanModeExecute: () => void;
  onPlanModeRevise: () => void;
  trailingContent?: ReactNode;
}) {
  const { t } = useI18n();
  const { copied, copy } = useClipboard();
  const isUser = message.role === 'user';
  const shortcutView = shortcutPresentation(message);
  const [isEditing, setIsEditing] = useState(false);
  const [editDraft, setEditDraft] = useState(message.content);
  const editInputRef = useRef<HTMLTextAreaElement>(null);
  const editFileInputRef = useRef<HTMLInputElement>(null);
  const isImageOnly = Boolean(
    message.attachments?.length
    && !message.content
    && !message.reasoning_content
    && !message.blocks?.length,
  );
  const {
    attachments: editAttachments,
    setAttachments: setEditAttachments,
    isDraggingFiles,
    resetDragState,
    addFiles: addEditFiles,
    handlePaste: handleEditPaste,
    handleDragEnter: handleEditDragEnter,
    handleDragOver: handleEditDragOver,
    handleDragLeave: handleEditDragLeave,
    handleDrop: handleEditDrop,
  } = useImageAttachments({
    supportsImages,
    interactionDisabled: actionsDisabled,
  });
  const isActiveStreaming = isActiveStreamingMessage(message, isLastMessage, runPhase);
  const { canCopy, canEdit, canRetry, retrySource } = getMessageActionState(message, previousUser, {
    isActiveStreaming,
  });
  const retryShortcutActions = retrySource ? shortcutPresentation(retrySource).actions : [];
  const showMessageActions = canCopy || canEdit || canRetry;

  useLayoutEffect(() => {
    const input = editInputRef.current;
    if (!isEditing || !input) return;
    input.style.height = 'auto';
    input.style.height = `${Math.min(Math.max(input.scrollHeight, 72), 240)}px`;
  }, [editDraft, isEditing]);

  useLayoutEffect(() => {
    if (!isEditing) return;
    const input = editInputRef.current;
    if (!input) return;
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
  }, [isEditing]);

  function beginEditing() {
    setEditDraft(message.content);
    setEditAttachments(message.attachments ?? []);
    setIsEditing(true);
  }

  function cancelEditing() {
    setEditDraft(message.content);
    setEditAttachments(message.attachments ?? []);
    resetDragState();
    setIsEditing(false);
  }

  function submitEdit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    const content = editDraft.trim();
    if ((!content && editAttachments.length === 0) || actionsDisabled || !message.id) return;
    setIsEditing(false);
    onRestart(message.id, content, editAttachments);
  }

  function handleEditKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.key === 'Escape') {
      event.preventDefault();
      cancelEditing();
      return;
    }
    if (event.key !== 'Enter' || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    event.currentTarget.form?.requestSubmit();
  }

  return (
    <>
      {showTimeSeparator ? (
        <div className="message-time-separator">
          <time dateTime={message.created_at}>{timeSeparatorLabel}</time>
        </div>
      ) : null}
      <article
        className={[
          'message-row',
          message.role,
          message.status === 'streaming' ? 'is-streaming' : '',
          isImageOnly ? 'is-image-only' : '',
          isEditing ? 'is-editing' : '',
        ].filter(Boolean).join(' ')}
      >
        {!isUser ? <MessageAvatar agent={agent} settings={settings} isUser={false} /> : null}
        <div className="message-body">
          <div className="message-meta">
            <strong>{participantName}</strong>
          </div>
          {isEditing ? (
            <form className="message-edit-form" onSubmit={submitEdit}>
              <div className="message-bubble message-edit-bubble">
                <div
                  className={`message-edit-drop-zone${isDraggingFiles ? ' is-dragging-files' : ''}`}
                  onDragEnter={handleEditDragEnter}
                  onDragOver={handleEditDragOver}
                  onDragLeave={handleEditDragLeave}
                  onDrop={handleEditDrop}
                >
                  {editAttachments.length > 0 ? (
                    <div className="message-edit-image-strip">
                      {editAttachments.map((attachment) => (
                        <div
                          className={`message-edit-image-preview${attachment.is_mask ? ' is-mask' : ''}`}
                          key={attachment.id}
                        >
                          <AttachmentImage attachment={attachment} alt={attachment.name} />
                          {supportsImageMasks && attachment.media_type === 'image/png' ? (
                            <button
                              type="button"
                              className={`message-edit-image-mask-button${attachment.is_mask ? ' is-active' : ''}`}
                              onClick={() => setEditAttachments((current) => (
                                toggleAttachmentMask(current, attachment.id)
                              ))}
                              disabled={
                                !attachment.is_mask
                                && !editAttachments.some((item) => (
                                  item.id !== attachment.id && !item.is_mask
                                ))
                              }
                              aria-pressed={Boolean(attachment.is_mask)}
                              aria-label={t(attachment.is_mask ? 'chat.maskImage' : 'chat.markAsMask')}
                              title={t(attachment.is_mask ? 'chat.maskImage' : 'chat.markAsMask')}
                            >
                              <Scan size={13} />
                            </button>
                          ) : null}
                          <button
                            type="button"
                            className="message-edit-image-remove-button"
                            onClick={() => setEditAttachments((current) => (
                              removeAttachment(current, attachment.id)
                            ))}
                            aria-label={t('chat.removeImage')}
                            title={t('chat.removeImage')}
                          >
                            <X size={13} />
                          </button>
                        </div>
                      ))}
                    </div>
                  ) : null}
                  <textarea
                    ref={editInputRef}
                    className="message-edit-textarea"
                    value={editDraft}
                    onChange={(event) => setEditDraft(event.target.value)}
                    onKeyDown={handleEditKeyDown}
                    onPaste={handleEditPaste}
                    aria-label={t('chat.editMessage')}
                    disabled={actionsDisabled}
                    rows={3}
                  />
                </div>
              </div>
              <div className="message-actions message-edit-actions">
                <input
                  ref={editFileInputRef}
                  className="composer-file-input"
                  type="file"
                  accept=".png,.jpg,.jpeg,.webp,.gif,image/png,image/jpeg,image/webp,image/gif"
                  multiple
                  onChange={(event) => {
                    void addEditFiles(Array.from(event.target.files ?? []));
                    event.target.value = '';
                  }}
                />
                <button
                  className="message-action-button message-edit-add-image"
                  type="button"
                  onClick={() => editFileInputRef.current?.click()}
                  disabled={actionsDisabled || !supportsImages || editAttachments.length >= MAX_IMAGE_COUNT}
                  aria-label={t('chat.addImage')}
                  title={t('chat.addImage')}
                >
                  <Paperclip size={15} />
                  <span>{t('chat.addImage')}</span>
                </button>
                <button
                  className="message-action-button"
                  type="button"
                  onClick={cancelEditing}
                  aria-label={t('chat.cancelEdit')}
                  title={t('chat.cancelEdit')}
                >
                  <X size={14} />
                  <span>{t('chat.cancelEdit')}</span>
                </button>
                <button
                  className="message-action-button is-primary"
                  type="submit"
                  disabled={actionsDisabled || (!editDraft.trim() && !message.attachments?.length)}
                  aria-label={t('chat.sendEdit')}
                  title={t('chat.sendEdit')}
                >
                  <Send size={14} />
                  <span>{t('chat.sendEdit')}</span>
                </button>
              </div>
            </form>
          ) : (
            <>
              <div className={`message-bubble${isUser && shortcutView.actions.length ? ' message-bubble--with-shortcuts' : ''}`}>
                {isUser && shortcutView.actions.length ? (
                  <div className="message-shortcut-strip" aria-label={t('chat.selectedShortcuts')}>
                    {shortcutView.actions.map((action) => (
                      <span
                        className="message-shortcut-chip"
                        key={`${action.kind}:${action.id}`}
                      >
                        {action.name}
                      </span>
                    ))}
                  </div>
                ) : null}
                <MessageContent
                  message={message}
                  isLastMessage={isLastMessage}
                  agentId={agent?.id ?? ''}
                  mcpServers={mcpServers}
                  retryStatus={retryStatus}
                  runPhase={runPhase}
                  onEditImage={onEditImage}
                  onApproveToolCall={onApproveToolCall}
                  planModeEvent={planModeEvent}
                  planModePending={planModePending}
                  planModeAnswersByCallId={planModeAnswersByCallId}
                  onPlanModeAnswer={onPlanModeAnswer}
                  onPlanModeExecute={onPlanModeExecute}
                  onPlanModeRevise={onPlanModeRevise}
                />
                {message.status === 'failed' ? <span className="message-status error">{failedLabel}</span> : null}
              </div>
              {showMessageActions ? (
                <div className="message-actions">
                  {canCopy ? (
                    <button
                      className="message-action-button"
                      type="button"
                      onClick={() => void copy(message.content)}
                      aria-label={t(copied ? 'chat.copied' : 'chat.copy')}
                      title={t(copied ? 'chat.copied' : 'chat.copy')}
                    >
                      {copied ? <Check size={15} /> : <Copy size={15} />}
                    </button>
                  ) : null}
                  {canEdit ? (
                    <button
                      className="message-action-button"
                      type="button"
                      onClick={beginEditing}
                      disabled={actionsDisabled}
                      aria-label={t('chat.editMessage')}
                      title={t('chat.editMessage')}
                    >
                      <Pencil size={15} />
                    </button>
                  ) : null}
                  {canRetry && retrySource ? (
                    <button
                      className="message-action-button"
                      type="button"
                      onClick={() => onRestart(
                        retrySource.id || retrySource.clientId,
                        retrySource.content,
                        retrySource.attachments,
                        retryShortcutActions,
                      )}
                      disabled={actionsDisabled}
                      aria-label={t('chat.retryMessage')}
                      title={t('chat.retryMessage')}
                    >
                      <RotateCcw size={15} />
                    </button>
                  ) : null}
                </div>
              ) : null}
            </>
          )}
          {trailingContent ? <div className="message-body-trailing">{trailingContent}</div> : null}
        </div>
        {isUser ? <MessageAvatar agent={agent} settings={settings} isUser /> : null}
      </article>
    </>
  );
});

export function MessageAvatar({
  agent,
  settings,
  isUser,
}: {
  agent?: Agent;
  settings: AppSettings;
  isUser: boolean;
}) {
  if (isUser) {
    return <AvatarBadge icon={settings.avatar_icon} color={settings.avatar_color} size={23} className="chat-avatar" />;
  }
  if (agent) {
    return <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} size={23} className="chat-avatar" />;
  }
  return <span className="chat-avatar avatar-muted"><Bot size={23} /></span>;
}

function MessageContent({
  message,
  isLastMessage,
  agentId,
  mcpServers,
  retryStatus,
  runPhase,
  onEditImage,
  onApproveToolCall,
  planModeEvent,
  planModePending,
  planModeAnswersByCallId,
  onPlanModeAnswer,
  onPlanModeExecute,
  onPlanModeRevise,
}: {
  message: UiMessage;
  isLastMessage: boolean;
  agentId: string;
  mcpServers: McpServer[];
  retryStatus: RetryStatus | null;
  runPhase: AgentRunPhase;
  onEditImage: MessageActions['onEditImage'];
  onApproveToolCall: MessageActions['onApproveToolCall'];
  planModeEvent: PlanModeEvent | null;
  planModePending: boolean;
  planModeAnswersByCallId: Record<string, string>;
  onPlanModeAnswer: (answer: string) => void;
  onPlanModeExecute: () => void;
  onPlanModeRevise: () => void;
}) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [previewAttachment, setPreviewAttachment] = useState<ImageAttachment | null>(null);
  const [imageDisplaySizes, setImageDisplaySizes] = useState<Record<string, MessageImageDisplaySize>>({});
  const blocks = message.blocks ?? [];
  // A run can leave an older assistant message marked as streaming when the
  // user steers the run or context compaction inserts a separator. Only the
  // newest assistant bubble owns transient loading indicators in that case.
  const isActiveStreaming = isActiveStreamingMessage(message, isLastMessage, runPhase);
  const displayContent = stripPlanModeProtocol(shortcutPresentation(message).content);
  const tools = blocks
    .filter((block): block is Extract<NonNullable<UiMessage['blocks']>[number], { type: 'tool' }> => block.type === 'tool')
    .map((block) => block.tool);
  const showRetryStatus = Boolean(retryStatus) && runPhase !== 'compacting_context';
  const emptyStreaming = (
    isActiveStreaming
    && !message.content
    && !message.reasoning_content
    && tools.length === 0
    && !showRetryStatus
  );
  const waitingAfterTool = (
    isActiveStreaming
    && blocks[blocks.length - 1]?.type === 'tool'
    && !showRetryStatus
  );
  const messageRows = groupToolBlocks(blocks);
  const showPlanLoading = planModePending
    && isActiveStreaming
    && !blocks.some((block) => block.type === 'tool' && block.tool.name === 'plan_mode_interaction');
  const showPlanStreaming = showPlanLoading && Boolean(planModeEvent);
  if (emptyStreaming) {
    return <TypingIndicator label={t('chat.sending')} />;
  }

  function handleImageLoad(attachmentId: string, event: SyntheticEvent<HTMLImageElement>) {
    const image = event.currentTarget;
    if (!image.naturalWidth || !image.naturalHeight) return;

    const scale = Math.min(
      MAX_MESSAGE_IMAGE_EDGE / image.naturalWidth,
      MAX_MESSAGE_IMAGE_EDGE / image.naturalHeight,
      1,
    );
    const nextSize = {
      width: Math.round(image.naturalWidth * scale),
      height: Math.round(image.naturalHeight * scale),
    };

    setImageDisplaySizes((current) => {
      const previous = current[attachmentId];
      if (previous?.width === nextSize.width && previous.height === nextSize.height) return current;
      return { ...current, [attachmentId]: nextSize };
    });
  }

  const singleImageDisplaySize = message.attachments?.length === 1
    ? imageDisplaySizes[message.attachments[0].id]
    : undefined;

  async function handleApprove(tool: ToolCallState, decision: 'approve' | 'reject' | 'always_approve') {
    const approvalId = typeof tool.arguments.approval_id === 'string' ? tool.arguments.approval_id : '';
    const argumentAgentId = typeof tool.arguments.agent_id === 'string' ? tool.arguments.agent_id : '';
    const resolvedAgentId = argumentAgentId || agentId;
    if (!approvalId || !resolvedAgentId) return;
    try {
      await onApproveToolCall(approvalId, resolvedAgentId, decision);
    } catch (cause) {
      toast.error(userErrorMessage(cause, {
        summary: t('error.conversationActionFailed'),
        recovery: t('error.retryConnection'),
      }));
      throw cause;
    }
  }

  return (
    <>
      {message.attachments?.length ? (
        <div
          className={`message-image-grid${message.attachments.length === 1 ? ' is-single' : ''}${
            singleImageDisplaySize ? ' has-sized-single' : ''
          }`}
          style={singleImageDisplaySize ? { width: `${singleImageDisplaySize.width}px` } : undefined}
        >
          {message.attachments.map((attachment) => {
            const imageUrl = attachmentImageUrl(attachment);
            const displaySize = message.attachments?.length === 1
              ? imageDisplaySizes[attachment.id]
              : undefined;
            return (
              <div
                className="message-image-preview"
                key={attachment.id}
                style={displaySize ? {
                  width: `${displaySize.width}px`,
                  aspectRatio: `${displaySize.width} / ${displaySize.height}`,
                  minHeight: 0,
                } : undefined}
              >
                <button
                  className="message-image-preview__open"
                  type="button"
                  onClick={() => setPreviewAttachment(attachment)}
                  title={t('chat.openImage')}
                  aria-label={`${t('chat.openImage')}: ${attachment.name}`}
                >
                  <AttachmentImage
                    attachment={attachment}
                    alt={attachment.name}
                    loading="lazy"
                    onLoad={(event) => handleImageLoad(attachment.id, event)}
                  />
                </button>
                <div className="message-image-preview__actions">
                  {attachment.source_type === 'local' ? (
                    <button
                      className="message-image-action"
                      type="button"
                      title={t('chat.downloadImage')}
                      aria-label={`${t('chat.downloadImage')}: ${attachment.name}`}
                      onClick={() => void downloadImageAttachment(attachment)}
                    >
                      <Download size={14} aria-hidden="true" />
                    </button>
                  ) : (
                    <a
                      className="message-image-action"
                      href={imageUrl}
                      download={attachment.name}
                      title={t('chat.downloadImage')}
                      aria-label={`${t('chat.downloadImage')}: ${attachment.name}`}
                    >
                      <Download size={14} aria-hidden="true" />
                    </a>
                  )}
                  <button
                    className="message-image-action"
                    type="button"
                    onClick={() => setPreviewAttachment(attachment)}
                    title={t('chat.openImage')}
                    aria-label={`${t('chat.openImage')}: ${attachment.name}`}
                  >
                    <Maximize2 size={14} aria-hidden="true" />
                  </button>
                  <button
                    className="message-image-action"
                    type="button"
                    onClick={() => onEditImage(attachment)}
                    title={t('chat.editImage')}
                    aria-label={`${t('chat.editImage')}: ${attachment.name}`}
                  >
                    <Pencil size={14} aria-hidden="true" />
                  </button>
                </div>
              </div>
            );
          })}
        </div>
      ) : null}
      {showPlanStreaming && planModeEvent ? <PlanModeCard event={planModeEvent} disabled onAnswer={onPlanModeAnswer} onExecute={onPlanModeExecute} onRevise={onPlanModeRevise} /> : null}
      {showPlanLoading && !showPlanStreaming ? <PlanModeLoadingCard /> : null}
      {blocks.length > 0 ? (
        <>
          {messageRows.map((row) => {
            if (row.type === 'reasoning') {
              return (
                <ReasoningDisclosure
                  key={`reasoning-${row.sourceIndex}`}
                  content={row.block.content}
                  isStreaming={isActiveStreaming && row.sourceIndex === blocks.length - 1}
                />
              );
            }
            if (row.type === 'text') {
              const blockContent = stripPlanModeProtocol(row.block.content);
              if (!blockContent) return null;
              const isStreamingTail = isActiveStreaming && row.sourceIndex === blocks.length - 1;
              return (
                <div
                  key={`text-${row.sourceIndex}`}
                  className={`message-markdown${isStreamingTail ? ' streaming-content' : ''}`}
                >
                  {isStreamingTail ? (
                    <StreamingMarkdown content={blockContent} />
                  ) : (
                    <MarkdownContent content={blockContent} />
                  )}
                </div>
              );
            }
            if (row.type === 'plan') {
              return <PlanModeHistory
                key={`plan-${row.tool.call_id}`}
                tool={row.tool}
                event={planModeEvent}
                pending={planModePending}
                submittedAnswer={planModeAnswersByCallId[row.tool.call_id] ?? ''}
                disabled={planModePending}
                onAnswer={onPlanModeAnswer}
                onExecute={onPlanModeExecute}
                onRevise={onPlanModeRevise}
              />;
            }
            if (row.type === 'tool-group') {
              return (
                <ToolCallGroup
                  key={`tool-group-${row.tools[0].call_id}`}
                  agentId={agentId}
                  tools={row.tools}
                  mcpServers={mcpServers}
                  onApprove={(tool, decision) => handleApprove(tool, decision)}
                />
              );
            }
            return (
              <ToolDisclosure
                key={row.block.tool.call_id}
                agentId={agentId}
                tool={row.block.tool}
                mcpServers={mcpServers}
                onApprove={(decision) => handleApprove(row.block.tool, decision)}
              />
            );
          })}
          {waitingAfterTool ? <TypingIndicator label={t('chat.sending')} /> : null}
        </>
      ) : displayContent ? (
        <div className={`message-markdown${isActiveStreaming ? ' streaming-content' : ''}`}>
          {isActiveStreaming ? (
            <StreamingMarkdown content={displayContent} />
          ) : (
            <MarkdownContent content={displayContent} />
          )}
        </div>
      ) : null}
      {showRetryStatus && retryStatus ? <RetryStatusIndicator retryStatus={retryStatus} /> : null}
      <Dialog
        open={Boolean(previewAttachment)}
        title={previewAttachment?.name || t('chat.imagePreview')}
        closeLabel={t('common.close')}
        onClose={() => setPreviewAttachment(null)}
        size="xl"
        className="image-preview-dialog"
        bodyClassName="image-preview-dialog__body"
        backdrop="plain"
      >
        {previewAttachment ? (
          <AttachmentImage
            className="image-preview-dialog__image"
            attachment={previewAttachment}
            alt={previewAttachment.name}
          />
        ) : null}
      </Dialog>
    </>
  );
}

function PlanModeHistory({
  tool,
  event: activeEvent,
  pending,
  submittedAnswer,
  disabled,
  onAnswer,
  onExecute,
  onRevise,
}: {
  tool: ToolCallState;
  event: PlanModeEvent | null;
  pending: boolean;
  submittedAnswer: string;
  disabled: boolean;
  onAnswer: (answer: string) => void;
  onExecute: () => void;
  onRevise: () => void;
}) {
  const { t } = useI18n();
  const event = parsePlanModeInteraction(tool.result?.structured_content ?? tool.arguments);
  if (!event) return null;
  const selectedAnswers = parsePlanAnswerMap(submittedAnswer);
  if (activeEvent && JSON.stringify(activeEvent) === JSON.stringify(event)) {
    return <PlanModeCard event={activeEvent} disabled={disabled || pending} onAnswer={onAnswer} onExecute={onExecute} onRevise={onRevise} />;
  }
  return (
    <section className="plan-mode-history" aria-label={t('chat.planModeInteraction')}>
      {event.type === 'questions' ? event.questions.map((question, index) => (
        <div className="plan-mode-history__question" key={question.id}>
          <strong>{index + 1}. {question.question}</strong>
          <ul>
            {question.options.map((option) => <li className={isPlanOptionSelected(selectedAnswers[question.id], option) ? 'is-selected' : undefined} key={option.id}>{isPlanOptionSelected(selectedAnswers[question.id], option) ? '✓ ' : ''}{option.title}</li>)}
            {question.allow_custom ? <li className={selectedAnswers[question.id] && !question.options.some((option) => isPlanOptionSelected(selectedAnswers[question.id], option)) ? 'is-selected' : undefined}>{selectedAnswers[question.id] && !question.options.some((option) => isPlanOptionSelected(selectedAnswers[question.id], option)) ? '✓ ' : ''}{t('chat.planModeCustomAnswer')}{selectedAnswers[question.id] && !question.options.some((option) => isPlanOptionSelected(selectedAnswers[question.id], option)) ? `: ${selectedAnswers[question.id]}` : ''}</li> : null}
          </ul>
        </div>
      )) : event.type === 'ready' ? (
        <div className="plan-mode-history__ready">
          <PlanModeReadyDetails event={event} />
        </div>
      ) : (
        <div className="plan-mode-history__question"><strong>{event.question}</strong><ul>{event.options.map((option) => <li key={option.id}>{option.label}</li>)}</ul></div>
      )}
    </section>
  );
}

function parsePlanAnswerMap(value: string): Record<string, string> {
  const map: Record<string, string> = {};
  for (const line of value.replace(/^计划问题回答：\n?/, '').split('\n')) {
    const match = line.match(/^\s*-\s*([^:]+):\s*(.*)\s*$/);
    if (match) map[match[1].trim()] = match[2].trim();
  }
  return map;
}

function isPlanOptionSelected(value: string | undefined, option: { id: string; title: string }): boolean {
  if (!value) return false;
  return value.split(/\s*,\s*/).some((item) => item === option.id || item === option.title);
}

function TypingIndicator({ label }: { label: string }) {
  return (
    <div className="typing-indicator" role="status" aria-label={label}>
      <span />
      <span />
      <span />
    </div>
  );
}

function RetryStatusIndicator({ retryStatus }: { retryStatus: RetryStatus }) {
  const { t } = useI18n();
  const retryKind = classifyRetryReason(retryStatus.reason);
  const label = t(`chat.retryingByReason.${retryKind}`);
  return (
    <div className="message-retry-status" role="status" aria-label={label}>
      <span className="message-retry-spinner" aria-hidden="true">
        <LoaderCircle size={14} />
      </span>
      <div className="message-retry-copy">
        <div className="message-retry-heading">
          <span className="message-retry-title">{label}</span>
          <span className="message-retry-progress">
            {retryStatus.attempt}/{retryStatus.maxAttempts}
          </span>
        </div>
        <span className="message-retry-reason" title={retryStatus.reason}>
          {retryStatus.reason}
        </span>
      </div>
    </div>
  );
}

function shouldShowTimeSeparator(message: UiMessage, previous?: UiMessage) {
  if (!previous) return true;
  const currentTime = new Date(message.created_at).getTime();
  const previousTime = new Date(previous.created_at).getTime();
  if (!Number.isFinite(currentTime) || !Number.isFinite(previousTime)) return false;
  return currentTime - previousTime >= 5 * 60 * 1000;
}
