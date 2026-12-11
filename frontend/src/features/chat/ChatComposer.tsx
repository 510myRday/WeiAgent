import {
  forwardRef,
  memo,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
  useId,
  type FormEvent,
  type KeyboardEvent,
} from 'react';
import {
  Brain,
  Check,
  ChevronDown,
  ChevronUp,
  Image as ImageIcon,
  ImagePlus,
  Lightbulb,
  ListPlus,
  LoaderCircle,
  Pencil,
  Scan,
  Send,
  ShieldAlert,
  Square,
  Target,
  Wrench,
  X,
  SlidersHorizontal,
} from 'lucide-react';

import type {
  ConversationUsage,
  Agent,
  GenerationMode,
  ImageAttachment,
  ImageModelConfig,
  ThinkingLevel,
  ChatShortcutAction,
} from '../../types';
import { AvatarBadge } from '../../components/AvatarPicker';
import { agentDisplayName } from '../../components/AgentListItem';
import { ImageSizeControl } from '../../components/ImageSizeControl';
import { Button, Dialog, useDismissiblePopover, useFeedback } from '../../components/ui';
import { useI18n } from '../../i18n';
import { readChatDraft, writeChatDraft } from './chatDrafts';
import { Menu } from '../../components/ui/Menu';
import { readComposerDraft, writeComposerDraft, type ComposerDraft } from './composerDrafts';
import {
  MAX_IMAGE_COUNT,
  createAttachmentId,
  removeAttachment,
  toggleAttachmentMask,
} from './imageAttachments';
import { useImageAttachments } from './useImageAttachments';
import { AttachmentImage } from './AttachmentImage';

const THINKING_LEVELS: ThinkingLevel[] = ['off', 'low', 'medium', 'high', 'x_high'];
const IMAGE_QUALITY_OPTIONS = ['auto', 'low', 'medium', 'high', 'standard', 'hd'];

type ComposerImageOptions = Pick<ImageModelConfig, 'size' | 'quality' | 'n'>;

export type QueuedChatMessage = {
  id: string;
  content: string;
  attachments?: readonly ImageAttachment[];
  generationMode?: GenerationMode;
  shortcutActions?: ChatShortcutAction[];
  planMode?: boolean;
  mentionAgentIds?: string[];
  /** Queue provenance. WeChat items are server-backed and use the same row UI. */
  source?: 'web' | 'weixin';
  channelId?: string;
  channelKey?: string;
  attachmentCount?: number;
};

export type ComposerShortcutItem = ChatShortcutAction & { label: string };

export type QueuedMessageMoveDirection = 'up' | 'down';

interface QueuedMessagesProps {
  queuedMessages: readonly QueuedChatMessage[];
  onEditQueuedMessage: (message: QueuedChatMessage) => void;
  onMoveQueuedMessage: (message: QueuedChatMessage, direction: QueuedMessageMoveDirection) => void;
  onRemoveQueuedMessage: (message: QueuedChatMessage) => void;
  onSteerQueuedMessage: (message: QueuedChatMessage) => void;
}

interface ChatComposerProps {
  disabled: boolean;
  mentionMembers?: Agent[];
  placeholder: string;
  inputLabel: string;
  isSending: boolean;
  isSavingModel: boolean;
  isModelSavePending: boolean;
  draftKey: string;
  supportsImages: boolean;
  supportsImageGeneration: boolean;
  generationMode: GenerationMode;
  imageOptions: ComposerImageOptions;
  imageSizeControlKey?: string;
  isSavingImageOptions: boolean;
  supportsThinking: boolean;
  thinkingLevel: ThinkingLevel;
  usage: ConversationUsage;
  /** Model context window size in tokens. */
  contextSize: number;
  onImageOptionsChange: (patch: Partial<ComposerImageOptions>) => void;
  onThinkingLevelChange: (level: ThinkingLevel) => void;
  onUnsupportedImage: () => void;
  onSend: (
    content: string,
    attachments: ImageAttachment[],
    generationMode: GenerationMode,
    shortcutActions: ChatShortcutAction[],
    planMode?: boolean,
    mentionAgentIds?: string[],
    goalMode?: boolean,
  ) => void;
  onSteer: (content: string, attachments: ImageAttachment[]) => void;
  onStop: () => void;
  shortcutItems?: ComposerShortcutItem[];
  planMode?: boolean;
  onPlanModeChange?: (enabled: boolean) => void;
  goalMode?: boolean;
  goalLoopIterations?: number;
  onGoalModeChange?: (enabled: boolean) => void;
  terminalPermissionMode?: 'request_approval' | 'full_access';
  terminalPermissionIsInherited?: boolean;
  isSavingTerminalPermission?: boolean;
  onTerminalPermissionModeChange?: (mode: 'request_approval' | 'full_access') => void;
  onCompress?: () => void;
  isCompressing?: boolean;
}

export type ChatComposerHandle = {
  addImageAttachment: (attachment: ImageAttachment) => void;
  restoreQueuedMessage: (message: QueuedChatMessage) => void;
};

export const ChatComposer = memo(forwardRef<ChatComposerHandle, ChatComposerProps>(function ChatComposer({
  disabled,
  mentionMembers,
  placeholder,
  inputLabel,
  isSending,
  isSavingModel,
  isModelSavePending,
  draftKey,
  supportsImages,
  supportsImageGeneration,
  generationMode,
  imageOptions,
  imageSizeControlKey,
  isSavingImageOptions,
  supportsThinking,
  thinkingLevel,
  usage,
  contextSize,
  onImageOptionsChange,
  onThinkingLevelChange,
  onUnsupportedImage,
  onSend,
  onSteer,
  onStop,
  shortcutItems = [],
  planMode = false,
  onPlanModeChange,
  goalMode = false,
  goalLoopIterations = 10000,
  onGoalModeChange,
  terminalPermissionMode,
  terminalPermissionIsInherited = false,
  isSavingTerminalPermission = false,
  onTerminalPermissionModeChange,
  onCompress = () => undefined,
  isCompressing = false,
}: ChatComposerProps, ref) {
  const { t, locale } = useI18n();
  const { toast } = useFeedback();
  const [draft, setDraft] = useState('');
  const [mentionAgentIds, setMentionAgentIds] = useState<string[]>([]);
  const mentionedAgents = (mentionMembers ?? []).filter((agent) => mentionAgentIds.includes(agent.id));
  const availableMembers = (mentionMembers ?? []).filter((agent) => !mentionAgentIds.includes(agent.id));
  const [mentionIndex, setMentionIndex] = useState(0);
  const [mentionsDismissed, setMentionsDismissed] = useState(false);
  const mentionListId = useId();
  const responseControlsId = useId();
  const showMentions = Boolean(!mentionsDismissed && mentionMembers && availableMembers.length > 0 && /^@[^\n]*$/.test(draft));
  const filteredMembers = availableMembers.filter((agent) => agentDisplayName(agent, t).toLowerCase().includes(draft.slice(1).toLowerCase()));
  const [thinkingOpen, setThinkingOpen] = useState(false);
  const [responseSettingsOpen, setResponseSettingsOpen] = useState(false);
  const [shortcutOpen, setShortcutOpen] = useState(false);
  const [permissionOpen, setPermissionOpen] = useState(false);
  const [shortcutActions, setShortcutActions] = useState<ChatShortcutAction[]>([]);
  const [shortcutIndent, setShortcutIndent] = useState(0);
  const [previewAttachment, setPreviewAttachment] = useState<ImageAttachment | null>(null);
  const formRef = useRef<HTMLFormElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const shortcutStripRef = useRef<HTMLDivElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const thinkingRef = useDismissiblePopover<HTMLDivElement>(thinkingOpen, () => setThinkingOpen(false));
  const shortcutRef = useDismissiblePopover<HTMLDivElement>(shortcutOpen, () => setShortcutOpen(false));
  const permissionRef = useDismissiblePopover<HTMLDivElement>(permissionOpen, () => setPermissionOpen(false));
  const {
    attachments,
    setAttachments,
    isDraggingFiles,
    resetDragState,
    addFiles,
    handlePaste,
    handleDragEnter,
    handleDragOver,
    handleDragLeave,
    handleDrop,
  } = useImageAttachments({
    scopeKey: draftKey,
    supportsImages: supportsImages || (supportsImageGeneration && generationMode === 'image'),
    // Images are still useful while a run is active: they travel with queued or
    // guidance messages instead of starting a new turn immediately.
    interactionDisabled: disabled,
    onUnsupportedImage,
  });
  const canAttachImages = supportsImages || (supportsImageGeneration && generationMode === 'image');
  const hydratedKeyRef = useRef('');
  const latestRef = useRef({ text: draft, meta: { attachments, mentions: mentionAgentIds, shortcuts: shortcutActions, generationMode, planMode } as ComposerDraft });
  latestRef.current = { text: draft, meta: { attachments, mentions: mentionAgentIds, shortcuts: shortcutActions, generationMode, planMode } };
  const callbacksRef = useRef({ onPlanModeChange, toast, t });
  callbacksRef.current = { onPlanModeChange, toast, t };

  function saveMetadata(key: string, value: ComposerDraft) {
    const hasDraft = value.attachments.length || value.mentions.length || value.shortcuts.length || value.planMode || value.generationMode === 'image';
    void writeComposerDraft(key, hasDraft ? value : null).catch(() => {
      callbacksRef.current.toast.error(callbacksRef.current.t('ux.draftStorageFailed'), { duration: 0 });
    });
  }

  useImperativeHandle(ref, () => ({
    addImageAttachment(attachment) {
      if (!canAttachImages) {
        onUnsupportedImage();
        return;
      }
      setAttachments((current) => (
        current.length >= MAX_IMAGE_COUNT
          ? current
          : [...current, { ...attachment, id: createAttachmentId(), is_mask: false }]
      ));
      inputRef.current?.focus();
    },
    restoreQueuedMessage(message) {
      const shortcutActions = message.shortcutActions ?? [];
      const prefix = shortcutActions.map((action) => {
        if (action.kind === 'skill') return t('chat.shortcutPreferSkill', { name: action.name });
        if (action.kind === 'mcp') return t('chat.shortcutPreferMcp', { name: action.name });
        return t('chat.shortcutPreferTool', { name: action.name });
      }).join('\n');
      const serializedPrefix = prefix ? `${prefix}\n\n` : '';
      const content = serializedPrefix && message.content.startsWith(serializedPrefix)
        ? message.content.slice(serializedPrefix.length)
        : message.content;
      setDraft(content);
      setMentionAgentIds(message.mentionAgentIds ?? []);
      setShortcutActions(shortcutActions);
      setAttachments((message.attachments ?? []).slice(0, MAX_IMAGE_COUNT).map((attachment) => ({
        ...attachment,
        id: createAttachmentId(),
      })));
      onPlanModeChange?.(Boolean(message.planMode));
      writeChatDraft(draftKey, content);
      inputRef.current?.focus();
    },
  }), [canAttachImages, draftKey, onPlanModeChange, onUnsupportedImage, setAttachments, t]);

  useLayoutEffect(() => {
    let disposed = false;
    hydratedKeyRef.current = '';
    setDraft(readChatDraft(draftKey));
    setShortcutActions([]);
    setMentionAgentIds([]);
    setAttachments([]);
    resetDragState();
    setThinkingOpen(false);
    setPermissionOpen(false);
    setShortcutOpen(false);
    setPreviewAttachment(null);
    void readComposerDraft(draftKey).then((stored) => {
      if (disposed) return;
      hydratedKeyRef.current = draftKey;
      if (!stored) return;
      setAttachments(stored.attachments);
      setMentionAgentIds(stored.mentions);
      setShortcutActions(stored.shortcuts);
      callbacksRef.current.onPlanModeChange?.(stored.planMode);
    }).catch(() => {
      if (!disposed) hydratedKeyRef.current = draftKey;
    });
    return () => {
      disposed = true;
      if (hydratedKeyRef.current !== draftKey) return;
      writeChatDraft(draftKey, latestRef.current.text);
      saveMetadata(draftKey, latestRef.current.meta);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [draftKey]);

  useEffect(() => {
    if (hydratedKeyRef.current === draftKey) saveMetadata(draftKey, latestRef.current.meta);
  }, [attachments, mentionAgentIds, shortcutActions, generationMode, planMode, draftKey]);

  useEffect(() => {
    const timer = window.setTimeout(() => writeChatDraft(draftKey, draft), 200);
    return () => window.clearTimeout(timer);
  }, [draft, draftKey]);

  useLayoutEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    input.style.height = 'auto';
    input.style.height = `${Math.min(Math.max(input.scrollHeight, 48), 168)}px`;
  }, [draft]);

  useLayoutEffect(() => {
    const strip = shortcutStripRef.current;
    setShortcutIndent(strip ? strip.offsetWidth + 8 : 0);
  }, [goalMode, shortcutActions]);

  function submitMessage(mode: 'send' | 'steer') {
    if (isModelSavePending || isSavingModel) return;
    const content = draft.trim();
    if ((!content && attachments.length === 0) || disabled) return;
    if (attachments.length && !canAttachImages) { onUnsupportedImage(); return; }
    const prefix = shortcutActions.map((action) => {
      if (action.kind === 'skill') return t('chat.shortcutPreferSkill', { name: action.name });
      if (action.kind === 'mcp') return t('chat.shortcutPreferMcp', { name: action.name });
      return t('chat.shortcutPreferTool', { name: action.name });
    }).join('\n');
    const submittedContent = prefix ? `${prefix}\n\n${content}` : content;
    const submittedAttachments = attachments;
    setDraft('');
    setMentionAgentIds([]);
    setShortcutActions([]);
    setAttachments([]);
    latestRef.current = { text: '', meta: { attachments: [], mentions: [], shortcuts: [], generationMode, planMode } };
    void writeComposerDraft(draftKey, null);
    writeChatDraft(draftKey, '');
    if (mode === 'steer') {
      if (content || submittedAttachments.length > 0) {
        onSteer(submittedContent, submittedAttachments);
      }
    } else if (goalMode) {
      onSend(
        submittedContent,
        submittedAttachments,
        generationMode,
        shortcutActions,
        planMode || undefined,
        mentionAgentIds.length > 0 ? mentionAgentIds : undefined,
        true,
      );
    } else {
      if (mentionAgentIds.length > 0) {
        onSend(submittedContent, submittedAttachments, generationMode, shortcutActions, planMode, mentionAgentIds);
      } else if (planMode) {
        onSend(submittedContent, submittedAttachments, generationMode, shortcutActions, true);
      } else {
        onSend(submittedContent, submittedAttachments, generationMode, shortcutActions);
      }
    }
  }

  function addShortcut(action: ChatShortcutAction) {
    const selectedAction: ChatShortcutAction = {
      kind: action.kind,
      id: action.id,
      name: action.name,
    };
    setShortcutActions((current) => current.some((item) => item.kind === selectedAction.kind && item.id === selectedAction.id)
      ? current
      : [...current, selectedAction]);
    setShortcutOpen(false);
    inputRef.current?.focus();
  }

  function handleSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    submitMessage('send');
  }

  function addMention(agent: Agent) {
    setMentionAgentIds((current) => current.includes(agent.id) ? current : [...current, agent.id]);
    setDraft('');
    inputRef.current?.focus();
  }

  function removeMention(agentId: string) {
    setMentionAgentIds((current) => current.filter((id) => id !== agentId));
    inputRef.current?.focus();
  }

  function handleKeyDown(event: KeyboardEvent<HTMLTextAreaElement>) {
    if (event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (showMentions && ['ArrowDown', 'ArrowUp', 'Escape'].includes(event.key)) {
      event.preventDefault();
      if (event.key === 'Escape') setMentionsDismissed(true);
      else setMentionIndex((index) => (index + (event.key === 'ArrowDown' ? 1 : -1) + filteredMembers.length) % Math.max(1, filteredMembers.length));
      return;
    }
    if (showMentions && event.key === 'Enter' && !event.shiftKey && filteredMembers.length) {
      event.preventDefault(); addMention(filteredMembers[Math.min(mentionIndex, filteredMembers.length - 1)]); return;
    }
    if (mentionAgentIds.length > 0 && !draft && event.key === 'Backspace') {
      setMentionAgentIds((current) => current.slice(0, -1));
    }

    if (event.key !== 'Enter' || event.shiftKey || event.nativeEvent.isComposing) return;
    event.preventDefault();
    if (disabled) return;
    // Image runs have no guidance channel, so Ctrl+Enter queues instead.
    if (isSending && generationMode !== 'image' && (event.ctrlKey || event.metaKey)) {
      submitMessage('steer');
      return;
    }
    formRef.current?.requestSubmit();
  }

  const canSend = Boolean(draft.trim() || attachments.length > 0) && (!attachments.length || canAttachImages);
  return (
    <form className="composer" ref={formRef} onSubmit={handleSubmit}>
      <div
        className={`composer-box${isDraggingFiles ? ' is-dragging-files' : ''}`}
        onDragEnter={handleDragEnter}
        onDragOver={handleDragOver}
        onDragLeave={handleDragLeave}
        onDrop={handleDrop}
      >
        {attachments.length > 0 ? (
          <div className="composer-image-strip">
            {!canAttachImages ? <p role="alert">{t('ux.attachmentModelMismatch')}</p> : null}
            {attachments.map((attachment) => (
              <div
                className={`composer-image-preview${attachment.is_mask ? ' is-mask' : ''}`}
                key={attachment.id}
              >
                <button
                  type="button"
                  className="composer-image-open-button"
                  onClick={() => setPreviewAttachment(attachment)}
                  title={t('chat.openImage')}
                  aria-label={t('chat.openImage') + ': ' + attachment.name}
                >
                  <AttachmentImage attachment={attachment} alt={attachment.name} />
                </button>
                {generationMode === 'image' && attachment.media_type === 'image/png' ? (
                  <button
                    type="button"
                    className={`composer-image-mask-button${attachment.is_mask ? ' is-active' : ''}`}
                    onClick={() => setAttachments((current) => (
                      toggleAttachmentMask(current, attachment.id)
                    ))}
                    disabled={
                      !attachment.is_mask
                      && !attachments.some((item) => item.id !== attachment.id && !item.is_mask)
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
                  className="composer-image-remove-button"
                  onClick={() => setAttachments((current) => (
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
        <div className="composer-input-line">
          {goalMode || shortcutActions.length > 0 ? (
            <div ref={shortcutStripRef} className="composer-shortcut-strip" aria-label={t('chat.selectedShortcuts')}>
              {goalMode ? (
                <span className="composer-shortcut-chip composer-goal-chip" title={t('chat.goalModeHint', { count: goalLoopIterations })}>
                  <Target size={12} aria-hidden="true" />
                  <span>{t('chat.goalModeChip', { count: goalLoopIterations })}</span>
                  <button
                    type="button"
                    onClick={() => onGoalModeChange?.(false)}
                    aria-label={t('chat.disableGoalMode')}
                    title={t('chat.disableGoalMode')}
                  >
                    <X size={12} />
                  </button>
                </span>
              ) : null}
              {shortcutActions.map((action) => (
                <span className="composer-shortcut-chip" key={`${action.kind}:${action.id}`}>
                  <span>{action.name}</span>
                  <button
                    type="button"
                    onClick={() => setShortcutActions((current) => current.filter((item) => item !== action))}
                    aria-label={t('chat.removeShortcut', { name: action.name })}
                    title={t('chat.removeShortcut', { name: action.name })}
                  >
                    <X size={12} />
                  </button>
                </span>
              ))}
            </div>
          ) : null}
          {mentionedAgents.length > 0 ? (
            <div className="group-member-mentions" aria-label={t('group.selectedMentions')}>
              {mentionedAgents.map((agent) => (
                <span className="group-member-mention" key={agent.id}>
                  <AvatarBadge
                    icon={agent.avatar_icon}
                    color={agent.avatar_color}
                    className="group-mention-avatar"
                  />
                  <span className="group-member-mention-label">@{agentDisplayName(agent, t)}</span>
                  <button
                    type="button"
                    aria-label={t('group.clearMention')}
                    title={t('group.clearMention')}
                    onClick={() => removeMention(agent.id)}
                  >
                    <X size={12} />
                  </button>
                </span>
              ))}
            </div>
          ) : null}
          {showMentions ? (
            <div id={mentionListId} className="group-mention-menu" role="listbox" aria-label={t('group.mentionMember')}>
              {filteredMembers.length ? filteredMembers.map((agent, index) => (
                <button
                  type="button"
                  key={agent.id}
                  id={`${mentionListId}-${index}`}
                  role="option"
                  aria-selected={index === Math.min(mentionIndex, filteredMembers.length - 1)}
                  tabIndex={-1}
                  aria-label={agentDisplayName(agent, t)}
                  onClick={() => addMention(agent)}
                >
                  <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} />
                  <span className="group-mention-option-copy">
                    <strong>{agentDisplayName(agent, t)}</strong>
                    {agent.description.trim() ? (
                      <small title={agent.description.trim()}>{agent.description.trim()}</small>
                    ) : null}
                  </span>
                </button>
              )) : <span>{t('group.noMatchingMember')}</span>}
            </div>
          ) : null}
          <textarea
            ref={inputRef}
            value={draft}
            onChange={(event) => { setDraft(event.target.value); setMentionIndex(0); setMentionsDismissed(false); }}
            onKeyDown={handleKeyDown}
            onPaste={handlePaste}
            placeholder={placeholder}
            aria-label={inputLabel}
            aria-controls={showMentions ? mentionListId : undefined}
            aria-activedescendant={showMentions && filteredMembers.length ? `${mentionListId}-${Math.min(mentionIndex, filteredMembers.length - 1)}` : undefined}
            disabled={disabled}
            style={{ textIndent: shortcutIndent ? `${shortcutIndent}px` : undefined }}
            rows={1}
          />
        </div>
        <div className="composer-toolbar">
          <div className="composer-toolbar-main">
            <div className="composer-controls">
              <div className="shortcut-control" ref={shortcutRef}>
                <button
                  type="button"
                  className={`composer-icon-button${shortcutOpen ? ' is-active' : ''}`}
                  onClick={() => setShortcutOpen((open) => !open)}
                  disabled={disabled || isSending || isCompressing}
                  aria-expanded={shortcutOpen}
                  aria-label={t('chat.shortcuts')}
                  title={t('chat.shortcuts')}
                >
                  <Wrench size={18} aria-hidden="true" />
                </button>
                {shortcutOpen ? (
                  <Menu className="shortcut-menu" onClose={() => setShortcutOpen(false)}>
                    <div className="shortcut-menu-title">{t('chat.shortcuts')}</div>
                    {shortcutItems.length > 0 ? shortcutItems.map((item) => {
                      const selected = shortcutActions.some((action) => (
                        action.kind === item.kind && action.id === item.id
                      ));
                      return (
                        <button
                          key={`${item.kind}:${item.id}`}
                          type="button"
                          role="menuitem"
                          className={selected ? 'is-selected' : undefined}
                          onClick={() => addShortcut(item)}
                          disabled={selected}
                        >
                          <span className="shortcut-menu-kind">{item.kind === 'mcp' ? 'MCP' : item.kind === 'skill' ? 'Skill' : t('chat.tool')}</span>
                          <span>{item.label}</span>
                          {selected ? <Check size={15} aria-hidden="true" /> : null}
                        </button>
                      );
                    }) : <div className="shortcut-menu-empty">{t('chat.noEnabledShortcuts')}</div>}
                    <button
                      type="button"
                      role="menuitemcheckbox"
                      aria-checked={goalMode}
                      onClick={() => {
                        onGoalModeChange?.(!goalMode);
                        setShortcutOpen(false);
                        inputRef.current?.focus();
                      }}
                    >
                      <span className="shortcut-menu-kind">{t('chat.command')}</span>
                      <span>{t('chat.goalCommand')}</span>
                      {goalMode ? <Check size={15} aria-hidden="true" /> : null}
                    </button>
                    <button type="button" onClick={() => { setShortcutOpen(false); onCompress(); }} disabled={isCompressing}>
                      <span className="shortcut-menu-kind">{t('chat.command')}</span>
                      <span>{t('chat.compressCommand')}</span>
                    </button>
                  </Menu>
                ) : null}
              </div>
            <input
              ref={fileInputRef}
              className="composer-file-input"
              type="file"
              accept=".png,.jpg,.jpeg,.webp,.gif,image/png,image/jpeg,image/webp,image/gif"
              multiple
              onChange={(event) => {
                void addFiles(Array.from(event.target.files ?? []));
                event.target.value = '';
              }}
            />
            <button
              type="button"
              className="composer-icon-button composer-add-image"
              onClick={() => fileInputRef.current?.click()}
              disabled={disabled}
              aria-label={t('chat.addImage')}
              title={t('chat.addImage')}
            >
              <ImagePlus size={18} />
            </button>
            {supportsImageGeneration ? (
              <button
                type="button"
                className={`thinking-button${generationMode === 'image' ? ' is-active' : ''}`}
                disabled
                aria-pressed={generationMode === 'image'}
                aria-label={t('chat.imageMode')}
                title={t('chat.imageMode')}
              >
                <ImageIcon size={17} />
                <span>{t('chat.imageMode')}</span>
              </button>
            ) : null}
            {supportsThinking || supportsImageGeneration ? <button type="button" className="composer-icon-button composer-settings-toggle" aria-expanded={responseSettingsOpen} aria-controls={responseControlsId} onClick={() => setResponseSettingsOpen((value) => !value)} title={t('ux.responseSettings')}><SlidersHorizontal size={18} /><span>{t('ux.responseSettings')}</span></button> : null}
            <div id={responseControlsId} className={`composer-detail-controls${responseSettingsOpen ? ' is-expanded' : ''}`}>
            {supportsThinking ? (
              <div className="thinking-control" ref={thinkingRef}>
                <button
                  type="button"
                  className={`thinking-button${thinkingLevel !== 'off' ? ' is-active' : ''}`}
                  onClick={() => setThinkingOpen((open) => !open)}
                  disabled={disabled || isSending}
                  aria-expanded={thinkingOpen}
                  aria-label={t('chat.thinking')}
                  title={t('chat.thinking')}
                >
                  <Brain size={17} />
                  <span>
                    {t('chat.thinkingLevelLabel', {
                      level: t(`chat.thinkingLevel.${thinkingLevel}`),
                    })}
                  </span>
                </button>
                {thinkingOpen ? (
                  <Menu className="thinking-menu" onClose={() => { setThinkingOpen(false); setPermissionOpen(false); }}>
                    {THINKING_LEVELS.map((level) => (
                      <button
                        key={level}
                        type="button"
                        role="menuitemradio"
                        aria-checked={thinkingLevel === level}
                        className={thinkingLevel === level ? 'is-selected' : ''}
                        onClick={() => {
                          onThinkingLevelChange(level);
                          setThinkingOpen(false);
                        }}
                      >
                        <span>{t(`chat.thinkingLevel.${level}`)}</span>
                        {thinkingLevel === level ? <Check size={15} /> : null}
                      </button>
                    ))}
                  </Menu>
                ) : null}
              </div>
            ) : null}
            {supportsImageGeneration ? (
              <div className="composer-image-options" aria-label={t('chat.imageSettings')}>
                <label className="composer-image-option composer-image-option--size">
                  <span>{t('provider.imageSize')}</span>
                  <ImageSizeControl
                    value={imageOptions.size}
                    resetKey={imageSizeControlKey}
                    selectAriaLabel={t('provider.imageSize')}
                    onChange={(size) => onImageOptionsChange({ size })}
                    disabled={disabled || isSending || isSavingImageOptions}
                  />
                </label>
                <label className="composer-image-option">
                  <span>{t('provider.imageQuality')}</span>
                  <select
                    value={imageOptions.quality ?? ''}
                    onChange={(event) => onImageOptionsChange({
                      quality: event.target.value || undefined,
                    })}
                    disabled={disabled || isSending || isSavingImageOptions}
                  >
                    <option value="">{t('provider.imageDefault')}</option>
                    {IMAGE_QUALITY_OPTIONS.map((quality) => (
                      <option key={quality} value={quality}>{quality}</option>
                    ))}
                  </select>
                </label>
                <label className="composer-image-option composer-image-option--count">
                  <span>{t('provider.imageCount')}</span>
                  <select
                    value={imageOptions.n ?? ''}
                    onChange={(event) => onImageOptionsChange({
                      n: event.target.value ? Number(event.target.value) : undefined,
                    })}
                    disabled={disabled || isSending || isSavingImageOptions}
                  >
                    <option value="">{t('provider.imageDefault')}</option>
                    {Array.from({ length: 10 }, (_, index) => index + 1).map((count) => (
                      <option key={count} value={count}>{count}</option>
                    ))}
                  </select>
                </label>
                {isSavingImageOptions ? (
                  <span
                    className="composer-image-options__saving"
                    title={t('tools.autoSave.saving')}
                    aria-label={t('tools.autoSave.saving')}
                  >
                    <LoaderCircle size={14} className="is-spinning" />
                  </span>
                ) : null}
              </div>
            ) : null}
            </div>
            </div>
            <div className={`composer-actions${generationMode !== 'image' && terminalPermissionMode ? ' has-terminal-permission' : ''}`}>
            {generationMode !== 'image' && onPlanModeChange ? (
              <div className="plan-mode-control">
                <button
                  type="button"
                  className={`thinking-button plan-mode-button${planMode ? ' is-active' : ''}`}
                  onClick={() => onPlanModeChange(!planMode)}
                  disabled={disabled || isSending}
                  aria-pressed={planMode}
                  aria-label={t('chat.planMode')}
                  title={t('chat.planMode')}
                >
                  <Lightbulb size={17} aria-hidden="true" />
                  <span>{t('chat.planMode')}</span>
                  <span className="plan-mode-switch" aria-hidden="true">
                    <span className="plan-mode-switch__thumb" />
                  </span>
                </button>
              </div>
            ) : null}
            {generationMode !== 'image' && terminalPermissionMode && onTerminalPermissionModeChange ? (
              <div className="thinking-control terminal-permission-control" ref={permissionRef}>
                <button
                  type="button"
                  className={`thinking-button terminal-permission-button${terminalPermissionMode === 'full_access' ? ' is-danger' : ''}`}
                  onClick={() => setPermissionOpen((open) => !open)}
                  disabled={disabled || isSending || isSavingTerminalPermission}
                  aria-expanded={permissionOpen}
                  aria-label={t('chat.terminalPermission')}
                  title={t(terminalPermissionIsInherited ? 'chat.terminalPermissionInherited' : 'chat.terminalPermissionOverride')}
                >
                  <ShieldAlert size={17} aria-hidden="true" />
                  <span>{t(terminalPermissionMode === 'full_access' ? 'tools.terminal.fullAccess' : 'tools.terminal.requestApproval')}</span>
                </button>
                {permissionOpen ? (
                  <Menu className="thinking-menu" onClose={() => { setThinkingOpen(false); setPermissionOpen(false); }}>
                    <div className="shortcut-menu-title">{t('chat.terminalPermission')}</div>
                    {(['request_approval', 'full_access'] as const).map((mode) => (
                      <button
                        key={mode}
                        type="button"
                        role="menuitemradio"
                        aria-checked={terminalPermissionMode === mode}
                        className={terminalPermissionMode === mode ? 'is-selected' : ''}
                        disabled={isSavingTerminalPermission}
                        onClick={() => {
                          setPermissionOpen(false);
                          onTerminalPermissionModeChange(mode);
                        }}
                      >
                        <span>{t(mode === 'full_access' ? 'tools.terminal.fullAccess' : 'tools.terminal.requestApproval')}</span>
                        {terminalPermissionMode === mode ? <Check size={15} /> : null}
                      </button>
                    ))}
                  </Menu>
                ) : null}
              </div>
            ) : null}
            <div className="conversation-usage">
              <ContextUsageRing
                used={usage.total_tokens}
                limit={contextSize}
                label={t('chat.contextUsage', {
                  used: formatTokenCount(usage.total_tokens, locale),
                  limit: formatTokenCount(Math.max(1, contextSize), locale),
                })}
                detailTitle={t('chat.contextUsageTitle')}
                detailUsed={t('chat.contextUsageUsed', {
                  percent: formatUsagePercent(usage.total_tokens, contextSize),
                  remaining: Math.max(
                    0,
                    100 - formatUsagePercent(usage.total_tokens, contextSize),
                  ),
                })}
                detailStats={t('chat.contextUsageStats', {
                  used: formatTokenCount(usage.total_tokens, locale),
                  limit: formatTokenCount(Math.max(1, contextSize), locale),
                })}
              />
            </div>
            {isSending && canSend ? (
              <button
                type="button"
                className="composer-queue-button"
                onClick={() => formRef.current?.requestSubmit()}
                disabled={disabled || !canSend}
                aria-label={t('chat.queueMessage')}
                title={t('chat.queueMessage')}
              >
                <ListPlus size={16} />
              </button>
            ) : null}
            <Button
              className={`send-button${isSending ? ' is-stopping' : ''}`}
              variant={isSending ? 'danger' : 'primary'}
              type="button"
              onClick={(event) => {
                // Keep this button out of the form's native activation path. Stopping a
                // run changes isSending synchronously, which can otherwise turn the
                // clicked button into a submit button before the click completes.
                event.preventDefault();
                if (isSending) {
                  onStop();
                } else {
                  formRef.current?.requestSubmit();
                }
              }}
              disabled={disabled || (!isSending && (isModelSavePending || isSavingModel || !canSend))}
              icon={isSending ? <Square className="stop-icon" size={16} /> : <Send size={17} />}
            >
              {isSending ? t('chat.stop') : t('chat.send')}
            </Button>
            </div>
          </div>
        </div>
      </div>
      <Dialog
        open={Boolean(previewAttachment)}
        title={previewAttachment?.name || t('chat.imagePreview')}
        closeLabel={t('common.close')}
        onClose={() => setPreviewAttachment(null)}
        size="xl"
        className="image-preview-dialog"
        bodyClassName="image-preview-dialog__body"
      >
        {previewAttachment ? (
          <AttachmentImage
            className="image-preview-dialog__image"
            attachment={previewAttachment}
            alt={previewAttachment.name}
          />
        ) : null}
      </Dialog>
    </form>
  );
}));

export function QueuedMessages({
  queuedMessages,
  onEditQueuedMessage,
  onMoveQueuedMessage,
  onRemoveQueuedMessage,
  onSteerQueuedMessage,
}: QueuedMessagesProps) {
  const { t } = useI18n();

  return queuedMessages.length > 0 ? (
    <div className="composer-queue" aria-label={t('chat.queuedMessages')}>
      {queuedMessages.map((message, index) => {
        const inbound = message.source === 'weixin';
        return (
          <div className="composer-queue-row" key={message.id}>
            <span className="composer-queue-index">{index + 1}</span>
            <span
              className="composer-queue-content"
              title={message.content || t('chat.queuedMessageImageOnly')}
            >
              {message.content || t('chat.queuedMessageImageOnly')}
            </span>
            {message.attachments && message.attachments.length > 0 ? (
              <span
                className="composer-queue-attachments"
                aria-label={t('chat.queuedMessageImages', { count: message.attachments.length })}
                title={t('chat.queuedMessageImages', { count: message.attachments.length })}
              >
                {message.attachments.slice(0, 3).map((attachment) => (
                  <span className="composer-queue-thumb" key={attachment.id}>
                    <AttachmentImage attachment={attachment} alt={attachment.name} />
                  </span>
                ))}
                {message.attachments.length > 3 ? (
                  <span className="composer-queue-thumb-more">
                    <ImageIcon size={12} aria-hidden="true" />
                    {message.attachments.length - 3}
                  </span>
                ) : null}
              </span>
            ) : message.attachmentCount ? (
              <span
                className="composer-queue-attachments"
                aria-label={t('chat.queuedMessageAttachments', { count: message.attachmentCount })}
                title={t('chat.queuedMessageAttachments', { count: message.attachmentCount })}
              >
                <ImageIcon size={12} aria-hidden="true" />
                {message.attachmentCount}
              </span>
            ) : null}
            {inbound ? null : (
              <button
                type="button"
                className="composer-queue-action"
                onClick={() => onEditQueuedMessage(message)}
                aria-label={t('chat.editQueuedMessage')}
                title={t('chat.editQueuedMessage')}
              >
                <Pencil size={14} />
              </button>
            )}
            {inbound ? null : (
              <button
                type="button"
                className="composer-queue-action"
                onClick={() => onMoveQueuedMessage(message, 'up')}
                disabled={index === 0}
                aria-label={t('chat.moveQueuedMessageUp')}
                title={t('chat.moveQueuedMessageUp')}
              >
                <ChevronUp size={14} />
              </button>
            )}
            {inbound ? null : (
              <button
                type="button"
                className="composer-queue-action"
                onClick={() => onMoveQueuedMessage(message, 'down')}
                disabled={index === queuedMessages.length - 1}
                aria-label={t('chat.moveQueuedMessageDown')}
                title={t('chat.moveQueuedMessageDown')}
              >
                <ChevronDown size={14} />
              </button>
            )}
            <button
              type="button"
              className="composer-queue-action"
              onClick={() => onSteerQueuedMessage(message)}
              disabled={Boolean(message.mentionAgentIds?.length)}
              aria-label={t('chat.steerQueuedMessage')}
              title={t('chat.steerQueuedMessage')}
            >
              <Send size={14} />
            </button>
            <button
              type="button"
              className="composer-queue-action"
              onClick={() => onRemoveQueuedMessage(message)}
              aria-label={t('chat.removeQueuedMessage')}
              title={t('chat.removeQueuedMessage')}
            >
              <X size={14} />
            </button>
          </div>
        );
      })}
    </div>
  ) : null;
}

function ContextUsageRing({
  used,
  limit,
  label,
  detailTitle,
  detailUsed,
  detailStats,
}: {
  used: number;
  limit: number;
  label: string;
  detailTitle: string;
  detailUsed: string;
  detailStats: string;
}) {
  const safeLimit = Math.max(1, Math.floor(limit) || 128000);
  const safeUsed = Math.max(0, used);
  const ratio = Math.min(1, safeUsed / safeLimit);
  const size = 16;
  const stroke = 2.25;
  const radius = (size - stroke) / 2;
  const circumference = 2 * Math.PI * radius;
  const dashOffset = circumference * (1 - ratio);

  return (
    <span
      className={`context-usage-ring${ratio >= 1 ? ' is-full' : ''}`}
    >
      <span className="context-usage-ring__icon" role="img" aria-label={label}>
        <svg width={size} height={size} viewBox={`0 0 ${size} ${size}`} aria-hidden="true">
          <circle
            className="context-usage-ring__track"
            cx={size / 2}
            cy={size / 2}
            r={radius}
            fill="none"
            strokeWidth={stroke}
          />
          <circle
            className="context-usage-ring__progress"
            cx={size / 2}
            cy={size / 2}
            r={radius}
            fill="none"
            strokeWidth={stroke}
            strokeDasharray={circumference}
            strokeDashoffset={dashOffset}
            strokeLinecap="round"
            transform={`rotate(-90 ${size / 2} ${size / 2})`}
          />
        </svg>
      </span>
      <span className="context-usage-ring__tooltip" role="tooltip">
        <span className="context-usage-ring__tooltip-title">{detailTitle}</span>
        <span className="context-usage-ring__tooltip-line">{detailUsed}</span>
        <span className="context-usage-ring__tooltip-line">{detailStats}</span>
      </span>
    </span>
  );
}

function formatTokenCount(value: number, locale: string): string {
  return new Intl.NumberFormat(locale === 'zh' ? 'zh-CN' : 'en-US', {
    notation: value >= 10_000 ? 'compact' : 'standard',
    maximumFractionDigits: 1,
  }).format(value);
}

function formatUsagePercent(used: number, limit: number): number {
  const safeLimit = Math.max(1, Math.floor(limit) || 128000);
  const safeUsed = Math.max(0, used);
  return Math.min(100, Math.round((safeUsed / safeLimit) * 100));
}
