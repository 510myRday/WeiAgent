import { WorkspaceReturn } from '../../components/layout/WorkspaceNavigation';
import { useRef, useEffect, useCallback, useMemo, useState } from 'react';
import {
  ArrowLeft,
  Plus,
  Settings2,
  Users,
  LoaderCircle,
} from 'lucide-react';
import type {
  Agent,
  AppSettings,
  Conversation,
  ChatGroup,
  GroupDispatch,
  ImageModelConfig,
  ImageAttachment,
  GenerationMode,
  ModelProvider,
  ModelProviderPayload,
  ThinkingLevel,
  UiMessageItem,
  UpdateAgentPayload,
  ChatShortcutAction,
  ChatChannel,
} from '../../types';
import { listGroups, listConversations, listChannels, deleteGroup, readActiveConversationRun, readGroupTasks, cancelGroupTask, stopGroupConversation, retryGroupCoordinator, removeChannelQueuedMessage, steerChannelQueuedMessage } from '../../api';
import { GroupEditor, GroupAvatar, GroupCollaborationPanel, GroupTaskDialog } from './GroupChat';
import { AGENT_SKILLS_CONFIG_CHANGED_EVENT, AGENT_TOOLS_CONFIG_CHANGED_EVENT, approveToolCall, compressConversationContext, readAgentMcpConfig, readAgentSkillsConfig, readAgentToolsConfig, readTaskPlans, updateAgentToolsConfig } from '../../api';
import type { McpServer, SkillSettings, TaskPlan, AgentToolsSettings } from '../../toolTypes';
import { pollWhileVisible, usePolling } from '../../hooks/usePolling';
import { useI18n } from '../../i18n';
import { useConversations, usePageVisibility } from '../../hooks';
import { AUTO_SAVE_DELAY_MS } from '../../hooks/useSerializedAutoSave';
import { AgentListItem, agentDisplayName } from '../../components/AgentListItem';
import { Button, IconButton, ListItem, PaneHeader, SearchInput, useFeedback } from '../../components/ui';
import {
  ChatComposer,
  QueuedMessages,
  type ChatComposerHandle,
  type QueuedChatMessage,
  type QueuedMessageMoveDirection,
  type ComposerShortcutItem,
} from './ChatComposer';
import { ConversationRow } from './ConversationRow';
import { TaskPlanPanel } from './TaskPlanPanel';
import { parsePlanModeInteraction } from './planModeProtocol';
import { getTaskPlanSyncKey, shouldShowTaskPlanPanel } from './taskPlanSync';
import { MessageAvatar, MessageList, type MessageListHandle } from './MessageList';
import { MessageTimeline, type MessageTimelineItem } from './MessageTimeline';
import { materializeImageAttachment } from './imageAttachments';
import { userErrorMessage } from '../../utils/userError';
import { compareNames, sortByName } from '../../utils/sort';
import { createChatDateFormatters, formatChatDateTime, formatChatTimelineTime } from './chatDateFormat';
import { sortAgentsByRecentConversation } from '../../utils/agentSorting';
import { readPersistedActiveGroupId, writePersistedActiveGroupId } from '../../utils/navigationState';
import { HtmlPreviewProvider } from './HtmlPreviewProvider';
import { collectPlanModeAnswers, findPendingPlanInteraction } from '../../hooks/conversationMessages';

interface ChatPanelProps {
  agents: Agent[];
  providers: ModelProvider[];
  isVisible: boolean;
  mode?: 'agents' | 'groups';
  activeAgentId: string;
  onAgentChange: (id: string) => void;
  onAgentEdit: (id: string, payload: UpdateAgentPayload) => Promise<Agent>;
  onProviderEdit: (
    id: string,
    payload: Partial<ModelProviderPayload>,
  ) => Promise<ModelProvider>;
  onOpenAgentSettings: (id: string) => void;
  onOpenMain: () => void;
  onBackToList: () => void;
  onCreateAgent: () => void;
  onOpenProviderSettings?: () => void;
  settings: AppSettings;
  openConversationId?: string;
  onConversationOpened?: () => void;
  latestConversationUpdatedAtByAgent: Record<string, string>;
  onAgentActivity: (agentId: string) => void;
  onUnreadCountChange: (count: number) => void;
  onGroupUnreadCountChange?: (count: number) => void;
  onOpenConversation?: (agentId: string, conversationId: string) => void;
}

type ModelOption = {
  value: string;
  providerId: string;
  modelId: string;
  label: string;
};

type PendingModelSave = {
  requestId: number;
  agentId: string;
  selection: ModelOption;
  previousValue: string;
};

type PendingImageOptionsSave = {
  requestId: number;
  providerId: string;
  modelId: string;
  options: ComposerImageOptions;
};

type ComposerImageOptions = Pick<ImageModelConfig, 'size' | 'quality' | 'n'>;

const EMPTY_MESSAGES: UiMessageItem[] = [];
const EMPTY_PROVIDER_ID = '00000000-0000-0000-0000-000000000000';
const THINKING_LEVEL_STORAGE_KEY = 'weiagent-thinking-levels';
const DEFAULT_THINKING_LEVEL: ThinkingLevel = 'high';

function isThinkingLevel(value: unknown): value is ThinkingLevel {
  return value === 'off'
    || value === 'low'
    || value === 'medium'
    || value === 'high'
    || value === 'x_high';
}

function readThinkingLevels(): Record<string, ThinkingLevel> {
  try {
    const parsed: unknown = JSON.parse(localStorage.getItem(THINKING_LEVEL_STORAGE_KEY) ?? '{}');
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
    return Object.fromEntries(
      Object.entries(parsed).filter((entry): entry is [string, ThinkingLevel] => isThinkingLevel(entry[1])),
    );
  } catch {
    return {};
  }
}

function writeThinkingLevels(levels: Record<string, ThinkingLevel>) {
  try {
    localStorage.setItem(THINKING_LEVEL_STORAGE_KEY, JSON.stringify(levels));
  } catch {
    // Local storage can be unavailable in restricted browser contexts.
  }
}

export function ChatPanel({
  agents,
  providers,
  isVisible,
  mode = 'agents',
  activeAgentId,
  onAgentChange,
  onAgentEdit,
  onProviderEdit,
  onOpenAgentSettings,
  onOpenMain,
  onBackToList,
  onCreateAgent,
  onOpenProviderSettings,
  settings,
  openConversationId,
  onConversationOpened,
  latestConversationUpdatedAtByAgent,
  onAgentActivity,
  onUnreadCountChange,
  onGroupUnreadCountChange,
  onOpenConversation,
}: ChatPanelProps) {
  const { t, locale } = useI18n();
  const { confirm, toast } = useFeedback();
  const [groupsError, setGroupsError] = useState('');
  const [groupsReload, setGroupsReload] = useState(0);
  const [agentFilter, setAgentFilter] = useState('');
  const [groupsLoading, setGroupsLoading] = useState(true);
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [activeGroupId, setActiveGroupId] = useState(readPersistedActiveGroupId);
  const [groupEditorOpen, setGroupEditorOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<ChatGroup | undefined>();
  const [pendingGoalMode, setPendingGoalMode] = useState(false);
  const [groupTasks, setGroupTasks] = useState<GroupDispatch[]>([]);
  const [inspectedTask, setInspectedTask] = useState<GroupDispatch | null>(null);
  const [pendingChildConversationId, setPendingChildConversationId] = useState('');
  const groupTasksRef = useRef<GroupDispatch[]>([]);
  const groupTaskStatusesRef = useRef<Map<string, string>>(new Map());
  const resumedGroupRunRef = useRef('');
  const groupIsSendingRef = useRef(false);
  const isGroupMode = mode === 'groups';
  const activeGroup = isGroupMode ? groups.find((group) => group.id === activeGroupId) : undefined;
  const coordinator = agents.find((agent) => agent.id === activeGroup?.coordinator_agent_id);
  const activeScopeId = isGroupMode ? activeGroup ? `group:${activeGroup.id}` : '' : activeAgentId;
  const hasActiveGroup = Boolean(activeGroup);
  const toolsAgentId = isGroupMode ? coordinator?.id ?? '' : activeAgentId;
  useEffect(() => {
    if (isGroupMode) writePersistedActiveGroupId(activeGroupId);
  }, [activeGroupId, isGroupMode]);
  useEffect(() => {
    if (isGroupMode && groups.length > 0 && activeGroupId && !groups.some((group) => group.id === activeGroupId)) {
      setActiveGroupId('');
    }
  }, [activeGroupId, groups, isGroupMode]);
  const groupsAliveRef = useRef(true);
  useEffect(() => { groupsAliveRef.current = true; return () => { groupsAliveRef.current = false; }; }, []);
  const refreshGroups = useCallback(async () => {
    try {
      const next = await listGroups();
      if (!groupsAliveRef.current) return;
      setGroups((current) => JSON.stringify(current) === JSON.stringify(next) ? current : next);
      setGroupsError('');
    } catch (cause) {
      if (groupsAliveRef.current) setGroupsError(userErrorMessage(cause, { summary: t('group.loadFailed') }));
    } finally { if (groupsAliveRef.current) setGroupsLoading(false); }
  }, [t]);
  useEffect(() => { void refreshGroups(); }, [refreshGroups, groupsReload]);
  usePolling(refreshGroups, 3000, isVisible, false);
  const {
    conversations,
    conversationsScopeId,
    activeConversationId,
    selectConversation,
    messages,
    conversationUsage,
    hasOlderMessages,
    isLoadingOlderMessages,
    isLoadingConversations,
    conversationsError,
    isLoadingChat,
    isSending,
    runPhase,
    retryStatus,
    runningConversationIds,
    unreadConversationIdsByAgent,
    planModeInteraction,
    planModePending,
    planModeStreamingInteraction,
    refreshUnreadState,
    markConversationRead,
    loadConversationsForAgent,
    refreshRunningConversations,
    loadMessages,
    appendContextCompactionEvent,
    loadOlderMessages,
    resumeActiveRun,
    detachActiveRun,
    cancelActiveSend,
    clearChat,
    send,
    pendingMessages,
    enqueueMessage,
    movePendingMessage,
    removePendingMessage,
    hasActiveRun,
    steerActiveRun,
    steerPendingMessage,
    createNewConversation,
    removeConversation,
    setConversationPinned,
    setConversationGoalMode,
  } = useConversations({
    activeAgentId: activeScopeId,
    newConversationTitle: t('conversation.newTitle'),
    imageOnlyConversationTitle: t('conversation.imagePromptTitle'),
    imageAttachmentTitleNote: t('conversation.imageAttachmentTitleNote'),
    runCancelledMessage: t('chat.runCancelled'),
    runInterruptedMessage: t('chat.runInterrupted'),
    onError: toast.error,
  });

  const [thinkingLevelsByAgent, setThinkingLevelsByAgent] = useState<Record<string, ThinkingLevel>>(
    readThinkingLevels,
  );
  const [planMode, setPlanMode] = useState(false);
  const [modelSelection, setModelSelection] = useState({ agentId: '', value: '' });
  const [isModelSavePending, setIsModelSavePending] = useState(false);
  const [isSavingModel, setIsSavingModel] = useState(false);
  const [imageOptionsDraft, setImageOptionsDraft] = useState<ComposerImageOptions>({});
  const [isSavingImageOptions, setIsSavingImageOptions] = useState(false);
  const [conversationFilter, setConversationFilter] = useState('');
  const [pinningConversationIds, setPinningConversationIds] = useState<Set<string>>(() => new Set());
  const [activeTimelineMessageIndex, setActiveTimelineMessageIndex] = useState<number | null>(null);
  const [taskPlans, setTaskPlans] = useState<TaskPlan[]>([]);
  const [isTaskPlanOpen, setIsTaskPlanOpen] = useState(false);
  const [isTaskPlanLoading, setIsTaskPlanLoading] = useState(false);
  const [mcpServers, setMcpServers] = useState<McpServer[]>([]);
  const [agentSkills, setAgentSkills] = useState<SkillSettings | null>(null);
  const [agentTools, setAgentTools] = useState<AgentToolsSettings | null>(null);
  const [isSavingTerminalPermission, setIsSavingTerminalPermission] = useState(false);
  const [isCompressing, setIsCompressing] = useState(false);
  const isPageVisible = usePageVisibility();
  const [channels, setChannels] = useState<ChatChannel[]>([]);
  const refreshChannels = useCallback(async () => {
    try {
      setChannels(await listChannels());
    } catch {
      // Channel queue visibility is best-effort and must not disrupt chat.
    }
  }, []);
  useEffect(() => {
    if (!isGroupMode || !activeConversationId) {
      setChannels([]);
      return;
    }
    void refreshChannels();
  }, [activeConversationId, isGroupMode, refreshChannels]);
  usePolling(
    refreshChannels,
    2000,
    isVisible && isPageVisible && isGroupMode && Boolean(activeConversationId),
    false,
  );
  const wechatQueuedMessages = useMemo<QueuedChatMessage[]>(() => channels.flatMap((channel) => {
    const items = channel.inbound_queue?.items ?? [];
    return items
      .filter((item) => item.conversation_id === activeConversationId
        || (item.conversation_id == null && channel.conversation_id === activeConversationId))
      .map((item) => ({
        id: `weixin:${channel.id}:${item.key}`,
        content: item.preview,
        attachmentCount: item.attachment_count,
        source: 'weixin' as const,
        channelId: channel.id,
        channelKey: item.key,
      }));
  }), [activeConversationId, channels]);
  const allQueuedMessages = useMemo<QueuedChatMessage[]>(
    () => [
      ...pendingMessages.map((message) => ({ ...message, source: 'web' as const })),
      ...wechatQueuedMessages,
    ],
    [pendingMessages, wechatQueuedMessages],
  );

  const conversationSearchRef = useRef<HTMLInputElement>(null);
  const messageListRef = useRef<MessageListHandle>(null);
  const composerRef = useRef<ChatComposerHandle>(null);
  const modelSaveTimerRef = useRef<number | undefined>(undefined);
  const modelSaveRequestRef = useRef(0);
  const pendingModelSaveRef = useRef<PendingModelSave | null>(null);
  const imageOptionsDraftRef = useRef<ComposerImageOptions>({});
  const imageOptionsSaveTimerRef = useRef<number | undefined>(undefined);
  const imageOptionsSaveRequestRef = useRef(0);
  const pendingImageOptionsSaveRef = useRef<PendingImageOptionsSave | null>(null);
  const imageOptionsSaveInFlightRef = useRef(false);
  const autoModelSelectionKeyRef = useRef<string | null>(null);
  const onAgentEditRef = useRef(onAgentEdit);
  const taskPlanRequestRef = useRef(0);
  const planModeRestoredConversationRef = useRef<string | null>(null);
  const planModeStorageKey = useCallback((conversationId: string) => (
    `weiagent:plan-mode:${activeScopeId}:${conversationId || 'new'}`
  ), [activeScopeId]);

  onAgentEditRef.current = onAgentEdit;
  imageOptionsDraftRef.current = imageOptionsDraft;
  groupIsSendingRef.current = isSending;

  const activeAgent = isGroupMode ? coordinator : agents.find((agent) => agent.id === activeAgentId);
  const sortedAgents = useMemo(
    () => sortAgentsByRecentConversation(agents, latestConversationUpdatedAtByAgent),
    [agents, latestConversationUpdatedAtByAgent],
  );
  const modelTargetAgent = coordinator ?? activeAgent;
  const selectedModelValue = modelSelection.agentId === modelTargetAgent?.id ? modelSelection.value : '';
  const pendingModelSelection = useMemo(() => {
    if (!selectedModelValue) return null;
    try {
      const parsed: unknown = JSON.parse(selectedModelValue);
      if (!Array.isArray(parsed)) return null;
      const [providerId, modelId] = parsed;
      if (typeof providerId !== 'string' || typeof modelId !== 'string') return null;
      return { providerId, modelId };
    } catch {
      return null;
    }
  }, [selectedModelValue]);
  const targetProviderId = pendingModelSelection?.providerId
    ?? normalizeModelProviderId(modelTargetAgent?.model_provider_id ?? '');
  const targetModelId = pendingModelSelection?.modelId ?? modelTargetAgent?.model_id;
  const activeProvider = providers.find(
    (provider) => provider.id === targetProviderId,
  );
  const activeModelConfig = activeProvider?.model_configs.find(
    (config) => config.model_id === targetModelId,
  );
  const supportsImages = activeModelConfig?.multimodal === true;
  const supportsImageGeneration = activeProvider?.provider_type === 'openai_images';
  const supportsThinking = activeModelConfig?.thinking === true;
  const preferredThinkingLevel = activeScopeId
    ? thinkingLevelsByAgent[activeScopeId] ?? DEFAULT_THINKING_LEVEL
    : DEFAULT_THINKING_LEVEL;
  const thinkingLevel = supportsThinking ? preferredThinkingLevel : 'off';
  // The provider determines the protocol. Drafts and previous chats cannot override it.
  const effectiveGenerationMode: GenerationMode = supportsImageGeneration ? 'image' : 'chat';
  const imageOptionSize = activeModelConfig?.image_options?.size;
  const imageOptionQuality = activeModelConfig?.image_options?.quality;
  const imageOptionCount = activeModelConfig?.image_options?.n;
  useEffect(() => {
    const pending = pendingImageOptionsSaveRef.current;
    if (
      pending
      && pending.providerId === activeProvider?.id
      && pending.modelId === targetModelId
    ) return;
    if (pending) {
      pendingImageOptionsSaveRef.current = null;
      imageOptionsSaveRequestRef.current += 1;
      if (imageOptionsSaveTimerRef.current !== undefined) {
        window.clearTimeout(imageOptionsSaveTimerRef.current);
        imageOptionsSaveTimerRef.current = undefined;
      }
    }
    const next = {
      size: imageOptionSize,
      quality: imageOptionQuality,
      n: imageOptionCount,
    };
    imageOptionsDraftRef.current = next;
    setImageOptionsDraft({
      ...next,
    });
    setIsSavingImageOptions(false);
  }, [
    imageOptionCount,
    imageOptionQuality,
    imageOptionSize,
    activeProvider?.id,
    targetModelId,
  ]);
  useEffect(() => () => {
    if (imageOptionsSaveTimerRef.current !== undefined) {
      window.clearTimeout(imageOptionsSaveTimerRef.current);
    }
  }, []);
  useEffect(() => {
    const conversationKey = planModeStorageKey(activeConversationId);
    const newConversationKey = planModeStorageKey('');
    const stored = window.sessionStorage.getItem(conversationKey) === '1'
      || (Boolean(activeConversationId) && window.sessionStorage.getItem(newConversationKey) === '1');
    if (activeConversationId && stored && window.sessionStorage.getItem(conversationKey) !== '1') {
      window.sessionStorage.setItem(conversationKey, '1');
      window.sessionStorage.removeItem(newConversationKey);
    }
    setPlanMode(stored);
    // Old builds stored interaction state globally per conversation. Pending
    // answers are now derived from the message order, so these are obsolete.
    window.sessionStorage.removeItem(`${conversationKey}:interaction-dismissed`);
    window.sessionStorage.removeItem(`${conversationKey}:submitted-answer`);
  }, [activeConversationId, planModeStorageKey]);
  useEffect(() => {
    if (effectiveGenerationMode === 'image') setPlanMode(false);
  }, [effectiveGenerationMode]);
  const modelOptions = useMemo<ModelOption[]>(() => sortByName(providers).flatMap((provider) =>
    [...provider.models].sort(compareNames).map((model) => ({
      value: JSON.stringify([provider.id, model]),
      providerId: provider.id,
      modelId: model,
      label: `${provider.name} | ${model}`,
    })),
  ), [providers]);
  const soleModelOption = modelOptions.length === 1 ? modelOptions[0] : undefined;
  const normalizedAgentProviderId = modelTargetAgent
    ? normalizeModelProviderId(modelTargetAgent.model_provider_id)
    : '';
  const configuredModelValue = modelTargetAgent && normalizedAgentProviderId && modelTargetAgent.model_id
    ? JSON.stringify([normalizedAgentProviderId, modelTargetAgent.model_id])
    : '';
  const activeModelValue = modelOptions.some((option) => option.value === configuredModelValue)
    ? configuredModelValue
    : '';
  const hasProvider = Boolean(activeProvider);
  const hasModel = Boolean(modelOptions.some((option) => (
    option.providerId === targetProviderId && option.modelId === targetModelId
  )));
  const isComposerDisabled = !activeAgent || !hasProvider || !hasModel;
  const composerPlaceholder = !activeAgent
    ? t(isGroupMode ? 'group.noGroupHint' : 'chat.placeholderDisabled')
    : !hasProvider
      ? t('chat.placeholderNoProvider')
      : !hasModel
        ? t('chat.placeholderNoModel')
        : effectiveGenerationMode === 'image'
          ? t('chat.imagePromptPlaceholder')
          : activeGroup ? t('group.placeholder') : t('chat.placeholder');
  const composerInputLabel = effectiveGenerationMode === 'image'
    ? t('chat.imagePromptLabel')
    : t('chat.messageLabel');
  const visibleMessages = activeAgent ? messages : EMPTY_MESSAGES;
  const persistedPlanInteraction = useMemo(
    () => findPendingPlanInteraction(visibleMessages),
    [visibleMessages],
  );
  const planModeAnswersByCallId = useMemo(
    () => collectPlanModeAnswers(visibleMessages),
    [visibleMessages],
  );
  useEffect(() => {
    const storedMode = activeConversationId
      && window.sessionStorage.getItem(planModeStorageKey(activeConversationId)) === '1';
    if (persistedPlanInteraction && storedMode && planModeRestoredConversationRef.current !== activeConversationId) {
      planModeRestoredConversationRef.current = activeConversationId;
      setPlanMode(true);
    }
  }, [activeConversationId, persistedPlanInteraction, planModeStorageKey]);
  const planModeEvent = useMemo(() => {
    if (!planMode) return null;
    const interaction = parsePlanModeInteraction(planModeInteraction)
      ?? planModeStreamingInteraction
      ?? (isSending ? null : parsePlanModeInteraction(persistedPlanInteraction));
    if (interaction) return interaction;
    return null;
  }, [isSending, persistedPlanInteraction, planMode, planModeInteraction, planModeStreamingInteraction]);
  const taskPlanSyncKey = useMemo(() => getTaskPlanSyncKey(messages), [messages]);
  const isTaskPlanningEnabled = Boolean(agentTools?.effective.task_planning.enabled);
  const showTaskPlanPanel = shouldShowTaskPlanPanel({
    hasActiveConversation: Boolean(activeConversationId),
    taskPlanningEnabled: isTaskPlanningEnabled,
    supportsImageGeneration,
    planMode,
  });
  const activeConversation = activeAgent
    ? conversations.find((conversation) => conversation.id === activeConversationId)
    : undefined;
  const goalMode = activeConversation?.goal_mode ?? (activeConversationId ? false : pendingGoalMode);
  const conversationBelongsToActiveScope = Boolean(activeConversationId)
    && conversationsScopeId === activeScopeId
    && conversations.some((conversation) => conversation.id === activeConversationId);

  const conversationActionError = useCallback((cause: unknown) => {
    return userErrorMessage(cause, {
      summary: t('error.conversationActionFailed'),
      recovery: t('error.retryConnection'),
    });
  }, [t]);

  useEffect(() => {
    setPendingGoalMode(false);
  }, [activeScopeId]);

  const handleGoalModeChange = useCallback((enabled: boolean) => {
    if (!activeConversationId) {
      setPendingGoalMode(enabled);
      return;
    }
    void setConversationGoalMode(activeConversationId, enabled).catch((error: unknown) => {
      toast.error(conversationActionError(error));
    });
  }, [activeConversationId, conversationActionError, setConversationGoalMode, toast]);

  const refreshTaskPlan = useCallback(async (silent = false) => {
    const requestId = ++taskPlanRequestRef.current;
    if (!activeConversationId || !isTaskPlanningEnabled) {
      setTaskPlans([]);
      setIsTaskPlanLoading(false);
      return;
    }
    if (!silent) setIsTaskPlanLoading(true);
    try {
      const plans = await readTaskPlans(activeConversationId);
      if (requestId === taskPlanRequestRef.current) setTaskPlans((current) => JSON.stringify(current) === JSON.stringify(plans) ? current : plans);
    } catch (error) {
      if (!silent && requestId === taskPlanRequestRef.current) {
        toast.error(userErrorMessage(error, {
          summary: t('chat.taskPlanLoading'),
          recovery: t('error.retryConnection'),
        }));
      }
    } finally {
      if (requestId === taskPlanRequestRef.current) setIsTaskPlanLoading(false);
    }
  }, [activeConversationId, isTaskPlanningEnabled, t, toast]);

  useEffect(() => {
    setTaskPlans([]);
    setIsTaskPlanOpen(false);
    void refreshTaskPlan();
  }, [activeConversationId, refreshTaskPlan]);

  useEffect(() => {
    let cancelled = false;
    setMcpServers([]);
    setAgentSkills(null);
    setAgentTools(null);
    if (!toolsAgentId) return undefined;

    const handleSkillsConfigChanged = (event: Event) => {
      const agentId = (event as CustomEvent<{ agentId?: string }>).detail?.agentId;
      if (agentId !== toolsAgentId) return;
      void readAgentSkillsConfig(toolsAgentId)
        .then((skills) => {
          if (!cancelled) setAgentSkills(skills);
        })
        .catch(() => {
          // Keep the current list when a follow-up refresh fails.
        });
    };
    const handleToolsConfigChanged = (event: Event) => {
      const agentId = (event as CustomEvent<{ agentId?: string }>).detail?.agentId;
      if (agentId !== toolsAgentId) return;
      void readAgentToolsConfig(toolsAgentId)
        .then((tools) => {
          if (!cancelled) setAgentTools(tools);
        })
        .catch(() => {
          // Keep the current tool state when a follow-up refresh fails.
        });
    };
    window.addEventListener(AGENT_SKILLS_CONFIG_CHANGED_EVENT, handleSkillsConfigChanged);
    window.addEventListener(AGENT_TOOLS_CONFIG_CHANGED_EVENT, handleToolsConfigChanged);

    void Promise.allSettled([
      readAgentMcpConfig(toolsAgentId),
      readAgentSkillsConfig(toolsAgentId),
      readAgentToolsConfig(toolsAgentId),
    ]).then(([mcp, skills, tools]) => {
      if (cancelled) return;
      setMcpServers(mcp.status === 'fulfilled' ? mcp.value.effective : []);
      setAgentSkills(skills.status === 'fulfilled' ? skills.value : null);
      if (tools.status === 'fulfilled') {
        const settings = tools.value;
        if (
          !hasActiveGroup &&
          settings.overrides.terminal.permission_mode !== undefined
          && settings.overrides.terminal.enabled === undefined
        ) {
          const overrides = {
            ...settings.overrides,
            terminal: {
              ...settings.overrides.terminal,
              enabled: settings.effective.terminal.enabled,
            },
          };
          setAgentTools({ ...settings, overrides });
          void updateAgentToolsConfig(toolsAgentId, overrides)
            .then((saved) => {
              if (!cancelled) setAgentTools(saved);
            })
            .catch((error) => {
              if (!cancelled) {
                toast.error(userErrorMessage(error, {
                  summary: t('tools.terminal.saveFailed'),
                  recovery: t('error.retryConnection'),
                }));
              }
            });
        } else {
          setAgentTools(settings);
        }
      } else {
        setAgentTools(null);
      }
    });

    return () => {
      cancelled = true;
      window.removeEventListener(AGENT_SKILLS_CONFIG_CHANGED_EVENT, handleSkillsConfigChanged);
      window.removeEventListener(AGENT_TOOLS_CONFIG_CHANGED_EVENT, handleToolsConfigChanged);
    };
  }, [toolsAgentId, hasActiveGroup, t, toast]);

  const shortcutItems = useMemo<ComposerShortcutItem[]>(() => {
    const items: ComposerShortcutItem[] = [];
    mcpServers
      .filter((server) => server.enabled)
      .forEach((server) => items.push({ kind: 'mcp', id: server.id, name: server.name, label: server.name }));
    agentSkills?.effective
      .filter((skill) => skill.enabled)
      .forEach((skill) => items.push({ kind: 'skill', id: skill.name, name: skill.name, label: skill.name }));
    const enabledTools = [
      ['web_search', t('tools.webSearch.name'), agentTools?.effective.web_search.enabled],
    ] as const;
    enabledTools.forEach(([id, label, enabled]) => {
      if (enabled) items.push({ kind: 'builtin_tool', id, name: label, label });
    });
    return items;
  }, [agentSkills, agentTools, mcpServers, t]);

  usePolling(() => refreshTaskPlan(true), 1200, Boolean(activeConversationId && isTaskPlanningEnabled && isPageVisible && isSending && isVisible), false);

  useEffect(() => {
    if (!activeConversationId || messages.length === 0) return;
    void refreshTaskPlan(true);
  }, [activeConversationId, messages.length, refreshTaskPlan, taskPlanSyncKey]);

  const filteredConversations = useMemo(() => {
    const query = conversationFilter.trim().toLowerCase();
    return conversations.filter((conversation) =>
      conversation.title.toLowerCase().includes(query),
    );
  }, [conversations, conversationFilter]);
  const dateFormatters = useMemo(() => createChatDateFormatters(locale), [locale]);
  const timelineItemsRef = useRef<MessageTimelineItem[]>([]);
  const timelineItems = useMemo<MessageTimelineItem[]>(() => {
    const result: MessageTimelineItem[] = [];
    let previousTimelineTimestamp: number | undefined;
    visibleMessages.forEach((item, index) => {
      const date = new Date(item.created_at);
      const timestamp = date.getTime();
      if (!Number.isFinite(timestamp)) return;
      if (previousTimelineTimestamp !== undefined && timestamp - previousTimelineTimestamp < 60_000) return;
      previousTimelineTimestamp = timestamp;
      result.push({
        messageIndex: index,
        dateLabel: dateFormatters.markerDate.format(date),
        timeLabel: dateFormatters.markerTime.format(date),
        preview: item.content.trim().replace(/\s+/g, ' ').slice(0, 48),
      });
    });
    // Keep the previous array identity when nothing changed so MessageTimeline
    // does not re-render on every stream flush.
    const previous = timelineItemsRef.current;
    const unchanged = previous.length === result.length && previous.every((item, index) => {
      const next = result[index];
      return item.messageIndex === next.messageIndex
        && item.dateLabel === next.dateLabel
        && item.timeLabel === next.timeLabel
        && item.preview === next.preview;
    });
    if (unchanged) return previous;
    timelineItemsRef.current = result;
    return result;
  }, [dateFormatters, visibleMessages]);
  const timelineMessageIndexes = useMemo(
    () => timelineItems.map((item) => item.messageIndex),
    [timelineItems],
  );

  useEffect(() => {
    const pending = pendingModelSaveRef.current;
    if (pending) {
      pendingModelSaveRef.current = null;
      void onAgentEdit(pending.agentId, {
        model_provider_id: pending.selection.providerId,
        model_id: pending.selection.modelId,
      }).catch((cause) => {
        toast.error(conversationActionError(cause));
      });
    }
    modelSaveRequestRef.current += 1;
    if (modelSaveTimerRef.current !== undefined) {
      window.clearTimeout(modelSaveTimerRef.current);
      modelSaveTimerRef.current = undefined;
    }
    setModelSelection({ agentId: modelTargetAgent?.id ?? '', value: activeModelValue });
    setIsModelSavePending(false);
    setIsSavingModel(false);
  }, [activeModelValue, conversationActionError, modelTargetAgent?.id, onAgentEdit, toast]);

  const handleThinkingLevelChange = useCallback((level: ThinkingLevel) => {
    if (!activeScopeId) return;
    setThinkingLevelsByAgent((current) => {
      const next = { ...current, [activeScopeId]: level };
      writeThinkingLevels(next);
      return next;
    });
  }, [activeScopeId]);

  async function handleTerminalPermissionModeChange(mode: 'request_approval' | 'full_access') {
    if (!toolsAgentId || !agentTools || isSavingTerminalPermission) return;
    if (agentTools.effective.terminal.permission_mode === mode) return;
    if (mode === 'full_access') {
      const confirmed = await confirm({
        title: t('tools.terminal.fullAccessTitle'),
        message: t('tools.terminal.fullAccessConfirm'),
        confirmLabel: t('tools.terminal.fullAccess'),
        tone: 'warning',
      });
      if (!confirmed) return;
    }

    const agentId = toolsAgentId;
    const overrides = {
      ...agentTools.overrides,
      terminal: {
        ...agentTools.overrides.terminal,
        enabled: agentTools.overrides.terminal.enabled ?? agentTools.effective.terminal.enabled,
        permission_mode: mode,
      },
    };
    setIsSavingTerminalPermission(true);
    try {
      const saved = await updateAgentToolsConfig(agentId, overrides);
      if (toolsAgentId === agentId) setAgentTools(saved);
    } catch (error) {
      toast.error(userErrorMessage(error, {
        summary: t('tools.terminal.saveFailed'),
        recovery: t('error.retryConnection'),
      }));
    } finally {
      setIsSavingTerminalPermission(false);
    }
  }

  useEffect(() => {
    if (
      !soleModelOption
      || !modelTargetAgent
      || isSavingModel
      || isSavingImageOptions
      || isSending
      || activeModelValue === soleModelOption.value
      || selectedModelValue === soleModelOption.value
    ) return;

    const selectionKey = `${modelTargetAgent.id}:${soleModelOption.value}`;
    if (autoModelSelectionKeyRef.current === selectionKey) return;
    autoModelSelectionKeyRef.current = selectionKey;

    const requestId = modelSaveRequestRef.current + 1;
    modelSaveRequestRef.current = requestId;
    pendingModelSaveRef.current = null;
    setModelSelection({ agentId: modelTargetAgent.id, value: soleModelOption.value });
    setIsModelSavePending(true);
    setIsSavingModel(true);
    void onAgentEdit(modelTargetAgent.id, {
      model_provider_id: soleModelOption.providerId,
      model_id: soleModelOption.modelId,
    }).catch((cause) => {
      if (modelSaveRequestRef.current === requestId) {
        setModelSelection({ agentId: modelTargetAgent.id, value: activeModelValue });
        setIsModelSavePending(false);
      }
      toast.error(conversationActionError(cause));
    }).finally(() => {
      if (modelSaveRequestRef.current === requestId) {
        setIsSavingModel(false);
      }
    });
  }, [
    activeModelValue,
    conversationActionError,
    isSavingImageOptions,
    isSavingModel,
    isSending,
    modelTargetAgent,
    modelTargetAgent?.id,
    onAgentEdit,
    selectedModelValue,
    soleModelOption,
    soleModelOption?.value,
    toast,
  ]);

  useEffect(() => () => {
    const pending = pendingModelSaveRef.current;
    pendingModelSaveRef.current = null;
    modelSaveRequestRef.current += 1;
    if (modelSaveTimerRef.current !== undefined) {
      window.clearTimeout(modelSaveTimerRef.current);
    }
    if (pending) {
      void onAgentEditRef.current(pending.agentId, {
        model_provider_id: pending.selection.providerId,
        model_id: pending.selection.modelId,
      }).catch(() => undefined);
    }
  }, []);

  useEffect(() => {
    detachActiveRun();
    clearChat();
    setConversationFilter('');
    if (!activeScopeId) return;
    void loadConversationsForAgent(activeScopeId);
  }, [activeScopeId, clearChat, detachActiveRun, loadConversationsForAgent]);

  useEffect(() => {
    if (!isVisible || !isPageVisible) return;
    const agentIds = [...agents.map((agent) => agent.id), ...groups.map((group) => `group:${group.id}`)];
    return pollWhileVisible(async () => {
      await Promise.all([
        refreshUnreadState(agentIds),
        activeScopeId ? refreshRunningConversations(activeScopeId) : Promise.resolve(),
      ]);
    }, 3000);
  }, [activeScopeId, agents, groups, isPageVisible, isVisible, refreshRunningConversations, refreshUnreadState]);

  useEffect(() => {
    const entries = Object.entries(unreadConversationIdsByAgent);
    onUnreadCountChange(entries.filter(([scope]) => !scope.startsWith('group:')).reduce((total, [, ids]) => total + ids.length, 0));
    onGroupUnreadCountChange?.(entries.filter(([scope]) => scope.startsWith('group:')).reduce((total, [, ids]) => total + ids.length, 0));
  }, [onUnreadCountChange, onGroupUnreadCountChange, unreadConversationIdsByAgent]);

  useEffect(() => {
    if (!openConversationId || !activeScopeId) return;
    if (!conversations.some((conversation) => conversation.id === openConversationId)) return;
    markConversationRead(activeScopeId, openConversationId);
    selectConversation(openConversationId);
    onConversationOpened?.();
    onOpenMain();
  }, [activeScopeId, conversations, markConversationRead, onConversationOpened, onOpenMain, openConversationId, selectConversation]);

  useEffect(() => {
    if (!activeConversationId || activeGroup || !conversationBelongsToActiveScope) return;
    let cancelled = false;
    void loadMessages(activeConversationId)
      .then((loaded) => {
        if (!cancelled && loaded) {
          return resumeActiveRun(activeConversationId, activeScopeId);
        }
        return undefined;
      })
      .catch((cause) => {
        if (!cancelled) {
          toast.error(conversationActionError(cause));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activeScopeId, activeGroup, activeConversationId, conversationBelongsToActiveScope, conversationActionError, loadMessages, resumeActiveRun, toast]);

  useEffect(() => {
    groupTasksRef.current = [];
    groupTaskStatusesRef.current = new Map();
    resumedGroupRunRef.current = '';
    setGroupTasks([]);
    setInspectedTask(null);
  }, [activeGroupId, activeConversationId]);

  const groupTranscriptVersionsRef = useRef(new Map<string, string>());
  useEffect(() => {
    if (!activeGroup || !activeConversation) return;
    if (!groupTranscriptVersionsRef.current.has(activeConversation.id)) {
      groupTranscriptVersionsRef.current.set(activeConversation.id, `${activeConversation.updated_at}:${activeConversation.message_count}`);
    }
  }, [activeGroup, activeConversation]);

  // Load the transcript and attach to an already-running coordinator stream
  // once per group conversation. Polling below reconciles external turns and tasks.
  useEffect(() => {
    if (
      !hasActiveGroup
      || !activeConversationId
      || !conversationBelongsToActiveScope
      || !isVisible
      || !isPageVisible
      || groupIsSendingRef.current
    ) return;
    let cancelled = false;
    void loadMessages(activeConversationId)
      .then((loaded) => {
        if (!cancelled && loaded) {
          return resumeActiveRun(activeConversationId, activeScopeId);
        }
        return undefined;
      })
      .catch((cause) => {
        if (!cancelled) toast.error(conversationActionError(cause));
      });
    return () => {
      cancelled = true;
    };
  }, [hasActiveGroup, activeConversationId, activeScopeId, conversationBelongsToActiveScope, isVisible, isPageVisible, loadMessages, resumeActiveRun, conversationActionError, toast]);

  useEffect(() => {
    if (!pendingChildConversationId || !conversations.some((c) => c.id === pendingChildConversationId)) return;
    selectConversation(pendingChildConversationId);
    setPendingChildConversationId('');
    onOpenMain();
  }, [conversations, pendingChildConversationId, selectConversation, onOpenMain]);

  useEffect(() => {
    if (
      !hasActiveGroup
      || !activeConversationId
      || !conversationBelongsToActiveScope
      || !isVisible
      || !isPageVisible
    ) return;
    let stopped = false;
    let polling = false;
    async function refresh() {
      if (polling) return;
      polling = true;
      try {
        const next = await readGroupTasks(activeConversationId);
        if (stopped) return;
        const previousStatuses = groupTaskStatusesRef.current;
        const nextStatuses = new Map(next.map((task) => [task.id, task.status]));
        groupTaskStatusesRef.current = nextStatuses;
        if (JSON.stringify(groupTasksRef.current) !== JSON.stringify(next)) {
          groupTasksRef.current = next;
          setGroupTasks(next);
          setInspectedTask((current) => current ? next.find((task) => task.id === current.id) ?? current : null);
        }
        if (groupIsSendingRef.current) return;

        // WeChat and other clients can start ordinary group turns too. Discover
        // those runs and reconcile fast replies that finished between polls.
        const externalRun = await readActiveConversationRun(activeConversationId);
        if (stopped || groupIsSendingRef.current) return;
        if (externalRun?.status === 'running') {
          if (resumedGroupRunRef.current !== externalRun.id) {
            resumedGroupRunRef.current = externalRun.id;
            void resumeActiveRun(activeConversationId, activeScopeId).catch((error: unknown) => console.warn('External group stream reconnect failed', error));
          }
          return;
        }
        // Compare lightweight conversation metadata before downloading history.
        const latest = (await listConversations(activeScopeId)).find((item) => item.id === activeConversationId);
        if (stopped || groupIsSendingRef.current) return;
        const version = latest ? `${latest.updated_at}:${latest.message_count}` : '';
        const transcriptChanged = Boolean(latest && groupTranscriptVersionsRef.current.get(activeConversationId) !== version);

        // A terminal task can persist its projected message just after the
        // status changes. Reconcile once; unchanged transcripts keep identity.
        const terminalTransition = next.some((task) => {
          const previous = previousStatuses.get(task.id);
          return previous !== undefined
            && previous !== task.status
            && (task.status === 'done' || task.status === 'cancelled');
        });
        if (terminalTransition || transcriptChanged) {
          const loaded = await loadMessages(activeConversationId, true);
          if (loaded && !stopped && latest) groupTranscriptVersionsRef.current.set(activeConversationId, version);
        }
      } catch (error) {
        if (!stopped) console.warn('Group status refresh failed', error);
      } finally { polling = false; }
    }
    const stop = pollWhileVisible(refresh, 1000);
    return () => { stopped = true; stop(); };
  }, [hasActiveGroup, activeConversationId, activeScopeId, conversationBelongsToActiveScope, isVisible, isPageVisible, loadMessages, resumeActiveRun]);

  async function handleCancelGroupTask(task: GroupDispatch) {
    try { await cancelGroupTask(task.conversation_id, task.id); setGroupTasks(await readGroupTasks(task.conversation_id)); }
    catch (error) { toast.error(conversationActionError(error)); }
  }
  async function handleStopGroup() {
    pendingMessages.forEach((message) => removePendingMessage(message.id));
    cancelActiveSend();
    try { await stopGroupConversation(activeConversationId); setGroupTasks(await readGroupTasks(activeConversationId)); }
    catch (error) { toast.error(conversationActionError(error)); }
  }
  async function handleDeleteGroup() {
    if (!activeGroup) return;
    if (!await confirm({ title: t('group.delete'), message: t('group.deleteConfirm'), confirmLabel: t('common.delete'), tone: 'danger' })) return;
    try {
      await deleteGroup(activeGroup.id); setGroups((current) => current.filter((group) => group.id !== activeGroup.id));
      setActiveGroupId(''); setGroupEditorOpen(false); clearChat();
    } catch (error) { toast.error(conversationActionError(error)); }
  }

  function handleAgentSelect(agentId: string) {
    onAgentChange(agentId);
  }

  function handleBackToAgents() {
    detachActiveRun();
    clearChat();
    setConversationFilter('');
    if (isGroupMode) setActiveGroupId('');
    else onAgentChange('');
  }

  const handleConversationSelect = useCallback((conversationId: string) => {
    if (isSending) detachActiveRun();
    markConversationRead(activeScopeId, conversationId);
    if (conversationId !== activeConversationId) selectConversation(conversationId);
    onOpenMain();
  }, [activeScopeId, activeConversationId, detachActiveRun, isSending, markConversationRead, onOpenMain, selectConversation]);

  const handleRestartMessage = useCallback((
    messageId: string,
    content: string,
    attachments: ImageAttachment[] = [],
    shortcutActions: ChatShortcutAction[] = [],
  ) => {
    if (
      !activeAgent
      || isSending
      || !messageId
      || (!content.trim() && attachments.length === 0)
    ) return;
    void send(
      content.trim(),
      activeScopeId,
      !supportsImageGeneration,
      attachments,
      supportsThinking ? thinkingLevel : 'off',
      effectiveGenerationMode,
      messageId,
      shortcutActions,
      planMode,
    );
  }, [
    activeAgent,
    activeScopeId,
    effectiveGenerationMode,
    isSending,
    planMode,
    send,
    supportsImageGeneration,
    supportsThinking,
    thinkingLevel,
  ]);

  async function handleModelChange(value: string) {
    if (!modelTargetAgent || isSavingModel || isSavingImageOptions || isSending) return;
    const selection = modelOptions.find((option) => option.value === value);
    if (!selection) return;

    if (modelSaveTimerRef.current !== undefined) {
      window.clearTimeout(modelSaveTimerRef.current);
      modelSaveTimerRef.current = undefined;
    }

    if (value === activeModelValue) {
      pendingModelSaveRef.current = null;
      modelSaveRequestRef.current += 1;
      setModelSelection({ agentId: modelTargetAgent.id, value: activeModelValue });
      setIsModelSavePending(false);
      return;
    }

    const requestId = modelSaveRequestRef.current + 1;
    modelSaveRequestRef.current = requestId;
    pendingModelSaveRef.current = {
      requestId,
      agentId: modelTargetAgent.id,
      selection,
      previousValue: activeModelValue,
    };
    setModelSelection({ agentId: modelTargetAgent.id, value });
    setIsModelSavePending(true);
    modelSaveTimerRef.current = window.setTimeout(() => {
      modelSaveTimerRef.current = undefined;
      void persistPendingModelSelection(requestId);
    }, AUTO_SAVE_DELAY_MS);
  }

  function handleImageOptionsChange(patch: Partial<ComposerImageOptions>) {
    if (
      !activeProvider
      || !activeModelConfig
      || !supportsImageGeneration
      || isSending
    ) return;
    const next = { ...imageOptionsDraftRef.current, ...patch };
    imageOptionsDraftRef.current = next;
    setImageOptionsDraft(next);
    setIsSavingImageOptions(true);
    const requestId = imageOptionsSaveRequestRef.current + 1;
    imageOptionsSaveRequestRef.current = requestId;
    pendingImageOptionsSaveRef.current = {
      requestId,
      providerId: activeProvider.id,
      modelId: activeModelConfig.model_id,
      options: next,
    };
    if (imageOptionsSaveTimerRef.current !== undefined) {
      window.clearTimeout(imageOptionsSaveTimerRef.current);
    }
    imageOptionsSaveTimerRef.current = window.setTimeout(() => {
      imageOptionsSaveTimerRef.current = undefined;
      void flushPendingImageOptionsSave();
    }, AUTO_SAVE_DELAY_MS);
  }

  async function flushPendingImageOptionsSave() {
    if (imageOptionsSaveInFlightRef.current) return;
    const pending = pendingImageOptionsSaveRef.current;
    if (!pending) return;
    pendingImageOptionsSaveRef.current = null;
    imageOptionsSaveInFlightRef.current = true;
    try {
      const provider = providers.find((item) => item.id === pending.providerId);
      const modelConfig = provider?.model_configs.find((config) => config.model_id === pending.modelId);
      if (!provider || !modelConfig) return;
      await onProviderEdit(provider.id, {
        model_configs: provider.model_configs.map((config) => (
          config.model_id === pending.modelId
            ? {
              ...config,
              image_options: {
                ...config.image_options,
                size: pending.options.size,
                quality: pending.options.quality,
                n: pending.options.n,
              },
            }
            : config
        )),
      });
    } catch (cause) {
      if (pending.requestId === imageOptionsSaveRequestRef.current) {
        const restored = {
          size: imageOptionSize,
          quality: imageOptionQuality,
          n: imageOptionCount,
        };
        imageOptionsDraftRef.current = restored;
        setImageOptionsDraft(restored);
        toast.error(userErrorMessage(cause, {
          summary: t('chat.imageOptionsSaveFailed'),
          recovery: t('error.retryConnection'),
        }));
      }
    } finally {
      imageOptionsSaveInFlightRef.current = false;
      if (pendingImageOptionsSaveRef.current) {
        imageOptionsSaveTimerRef.current = window.setTimeout(() => {
          imageOptionsSaveTimerRef.current = undefined;
          void flushPendingImageOptionsSave();
        }, 0);
      } else if (pending.requestId === imageOptionsSaveRequestRef.current) {
        setIsSavingImageOptions(false);
      }
    }
  }

  async function persistPendingModelSelection(requestId: number) {
    const pending = pendingModelSaveRef.current;
    if (!pending || pending.requestId !== requestId || modelSaveRequestRef.current !== requestId) return;
    pendingModelSaveRef.current = null;
    setIsModelSavePending(false);
    setIsSavingModel(true);
    try {
      await onAgentEdit(pending.agentId, {
        model_provider_id: pending.selection.providerId,
        model_id: pending.selection.modelId,
      });
    } catch (cause) {
      if (modelSaveRequestRef.current === requestId) {
        setModelSelection({ agentId: pending.agentId, value: pending.previousValue });
        setIsModelSavePending(false);
      }
      toast.error(conversationActionError(cause));
    } finally {
      if (modelSaveRequestRef.current === requestId) {
        setIsSavingModel(false);
      }
    }
  }

  const handleNewConversation = useCallback(() => {
    if (!activeAgent) return;
    onAgentActivity(activeScopeId);
    const isCurrentConversationEmpty = Boolean(
      activeConversation && activeConversation.message_count === 0,
    );
    if (isSending) detachActiveRun();
    if (!isSending && isCurrentConversationEmpty) {
      onOpenMain();
      return;
    }
    void createNewConversation(activeScopeId)
      .then(() => onOpenMain())
      .catch((cause) => {
        toast.error(conversationActionError(cause));
      });
  }, [activeAgent, activeScopeId, activeConversation, conversationActionError, createNewConversation, detachActiveRun, isSending, onAgentActivity, onOpenMain, toast]);

  const handleDeleteConversation = useCallback(async (conversationId: string) => {
    if (!activeAgent) return;
    const confirmed = await confirm({
      title: t('conversation.delete'),
      message: t('conversation.deleteConfirm'),
      confirmLabel: t('common.delete'),
      tone: 'danger',
    });
    if (!confirmed) return;
    if (isSending && conversationId === activeConversationId) cancelActiveSend();
    try {
      await removeConversation(conversationId, activeScopeId);
      toast.success(t('notification.conversationDeleted'));
    } catch (cause) {
      toast.error(conversationActionError(cause));
    }
  }, [
    activeAgent,
    activeScopeId,
    activeConversationId,
    cancelActiveSend,
    confirm,
    conversationActionError,
    isSending,
    removeConversation,
    t,
    toast,
  ]);

  const handlePinConversation = useCallback(async (conversation: Conversation) => {
    setPinningConversationIds((current) => new Set(current).add(conversation.id));
    try {
      await setConversationPinned(conversation.id, !conversation.is_pinned);
      toast.success(t(conversation.is_pinned
        ? 'notification.conversationUnpinned'
        : 'notification.conversationPinned'));
    } catch (cause) {
      toast.error(conversationActionError(cause));
    } finally {
      setPinningConversationIds((current) => {
        const next = new Set(current);
        next.delete(conversation.id);
        return next;
      });
    }
  }, [conversationActionError, setConversationPinned, t, toast]);

  const handleSendMessage = useCallback((
    content: string,
    attachments: ImageAttachment[],
    _imageMode: GenerationMode,
    shortcutActions: ChatShortcutAction[],
    requestedPlanMode = false,
    mentionAgentIds?: string[],
    requestedGoalMode = false,
  ) => {
    if (
      !activeAgent
      || isModelSavePending
      || isSavingModel
      || isSavingImageOptions
    ) return;
    const isStreamMode = !supportsImageGeneration;
    const thinking = supportsThinking ? thinkingLevel : 'off';
    const mode = effectiveGenerationMode;
    if (isSending) {
      enqueueMessage(content, activeScopeId, isStreamMode, attachments, thinking, mode, shortcutActions, requestedPlanMode, mentionAgentIds, requestedGoalMode || goalMode);
    } else {
      void send(content, activeScopeId, isStreamMode, attachments, thinking, mode, undefined, shortcutActions, requestedPlanMode, mentionAgentIds, requestedGoalMode || goalMode);
    }
    onAgentActivity(activeScopeId);
  }, [
    activeAgent,
    activeScopeId,
    effectiveGenerationMode,
    isModelSavePending,
    isSavingImageOptions,
    isSavingModel,
    isSending,
    enqueueMessage,
    goalMode,
    onAgentActivity,
    send,
    supportsImageGeneration,
    supportsThinking,
    thinkingLevel,
  ]);

  const handleCompress = useCallback(async () => {
    if (!activeConversationId || isSending || isCompressing) return;
    const confirmed = await confirm({
      title: t('chat.compressTitle'),
      message: t('chat.compressMessage'),
      confirmLabel: t('chat.compressConfirm'),
      tone: 'default',
    });
    if (!confirmed) return;
    setIsCompressing(true);
    try {
      const event = await compressConversationContext(activeConversationId);
      appendContextCompactionEvent(activeConversationId, event);
      toast.success(t('chat.contextCompactedManual'));
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : t('chat.compressFailed'));
    } finally {
      setIsCompressing(false);
    }
  }, [activeConversationId, appendContextCompactionEvent, confirm, isCompressing, isSending, t, toast]);

  const handleSteerMessage = useCallback((content: string, attachments: ImageAttachment[]) => {
    // While the initial run request is still in flight there is no run id to
    // steer yet. Queue the message instead of dropping it.
    if (!hasActiveRun()) {
      handleSendMessage(content, attachments, effectiveGenerationMode, []);
      return;
    }
    void steerActiveRun(content, attachments);
  }, [effectiveGenerationMode, handleSendMessage, hasActiveRun, steerActiveRun]);

  const answerPlanModeQuestion = useCallback((answer: string) => {
    if (!answer.trim()) return;
    let content = answer;
    try {
      const parsed = JSON.parse(answer) as unknown;
      if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
        content = `计划问题回答：\n${Object.entries(parsed as Record<string, unknown>)
          .map(([id, value]) => `- ${id}: ${Array.isArray(value) ? value.join(', ') : String(value)}`)
          .join('\n')}`;
      }
    } catch {
      // A legacy single-option answer is already readable text.
    }
    composerRef.current?.restoreQueuedMessage({
      id: 'plan-answer',
      content,
      generationMode: 'chat',
      planMode: true,
    });
    window.setTimeout(() => {
      const input = document.querySelector<HTMLTextAreaElement>('.composer-box textarea');
      input?.form?.requestSubmit();
    }, 0);
  }, []);

  const handlePlanModeChange = useCallback((enabled: boolean) => {
    setPlanMode(enabled);
    const key = planModeStorageKey(activeConversationId);
    if (enabled) window.sessionStorage.setItem(key, '1');
    else window.sessionStorage.removeItem(key);
  }, [activeConversationId, planModeStorageKey]);

  const executePlanMode = useCallback(() => {
    planModeRestoredConversationRef.current = activeConversationId;
    handlePlanModeChange(false);
    const content = `计划执行确认：${t('chat.planModeExecuteMessage')}`;
    composerRef.current?.restoreQueuedMessage({
      id: 'plan-execute',
      content,
      generationMode: 'chat',
      planMode: false,
    });
    window.setTimeout(() => {
      const input = document.querySelector<HTMLTextAreaElement>('.composer-box textarea');
      input?.form?.requestSubmit();
    }, 0);
  }, [activeConversationId, handlePlanModeChange, t]);

  const revisePlanMode = useCallback(() => {
    composerRef.current?.restoreQueuedMessage({
      id: 'plan-revise',
      content: t('chat.planModeReviseMessage'),
      generationMode: 'chat',
      planMode: true,
    });
    window.setTimeout(() => {
      const input = document.querySelector<HTMLTextAreaElement>('.composer-box textarea');
      input?.focus();
      input?.select();
    }, 0);
  }, [t]);

  const handleEditQueuedMessage = useCallback((message: QueuedChatMessage) => {
    composerRef.current?.restoreQueuedMessage(message);
    removePendingMessage(message.id);
  }, [removePendingMessage]);

  const applyChannelQueueResponse = useCallback((channel: ChatChannel) => {
    setChannels((current) => current.map((item) => (item.id === channel.id ? channel : item)));
  }, []);

  const handleMoveQueuedMessage = useCallback((
    message: QueuedChatMessage,
    direction: QueuedMessageMoveDirection,
  ) => {
    if (message.source === 'weixin') return;
    movePendingMessage(message.id, direction);
  }, [movePendingMessage]);

  const handleRemoveQueuedMessage = useCallback((message: QueuedChatMessage) => {
    if (message.source !== 'weixin' || !message.channelId || !message.channelKey) {
      removePendingMessage(message.id);
      return;
    }
    void removeChannelQueuedMessage(message.channelId, message.channelKey)
      .then(applyChannelQueueResponse)
      .catch((cause) => {
        void refreshChannels();
        toast.error(conversationActionError(cause));
      });
  }, [applyChannelQueueResponse, conversationActionError, refreshChannels, removePendingMessage, toast]);

  const handleSteerQueuedMessage = useCallback((message: QueuedChatMessage) => {
    if (message.source !== 'weixin' || !message.channelId || !message.channelKey) {
      void steerPendingMessage(message.id);
      return;
    }
    if (!hasActiveRun()) return;
    void steerChannelQueuedMessage(message.channelId, message.channelKey)
      .then(applyChannelQueueResponse)
      .catch((cause) => {
        void refreshChannels();
        toast.error(conversationActionError(cause));
      });
  }, [applyChannelQueueResponse, conversationActionError, hasActiveRun, refreshChannels, steerPendingMessage, toast]);

  const handleUnsupportedImage = useCallback(() => {
    toast.warning(t('chat.imageUnsupportedModel'));
  }, [t, toast]);

  const handleReferenceImage = useCallback(async (attachment: ImageAttachment) => {
    try {
      const materialized = await materializeImageAttachment(attachment);
      composerRef.current?.addImageAttachment(materialized);
    } catch (cause) {
      toast.error(userErrorMessage(cause, {
        summary: t('chat.imageLoadFailed'),
        recovery: t('error.retryConnection'),
      }));
    }
  }, [t, toast]);

  const handleLoadOlderMessages = useCallback(async () => {
    if (!activeConversationId || isLoadingOlderMessages) return false;
    return loadOlderMessages(activeConversationId);
  }, [activeConversationId, isLoadingOlderMessages, loadOlderMessages]);

  const handleApproveToolCall = useCallback(async (
    approvalId: string,
    agentId: string,
    decision: 'approve' | 'reject' | 'always_approve',
  ) => {
    await approveToolCall(approvalId, agentId, decision);
  }, []);

  const handleTimelineSelect = useCallback((messageIndex: number) => {
    messageListRef.current?.scrollToMessage(messageIndex);
    setActiveTimelineMessageIndex(messageIndex);
  }, []);

  useEffect(() => {
    const handleShortcut = (event: globalThis.KeyboardEvent) => {
      if (!isVisible || event.repeat || document.querySelector('[role="dialog"]')) return;
      const commandKey = event.ctrlKey || event.metaKey;
      if (commandKey && event.key.toLowerCase() === 'k') {
        event.preventDefault();
        conversationSearchRef.current?.focus();
        return;
      }
      if (commandKey && event.key.toLowerCase() === 'n' && activeAgent) {
        event.preventDefault();
        handleNewConversation();
        return;
      }
    };
    window.addEventListener('keydown', handleShortcut);
    return () => window.removeEventListener('keydown', handleShortcut);
  }, [activeAgent, activeAgent?.id, activeConversation?.id, activeConversation?.message_count, handleNewConversation, isSending, isVisible]);

  const formatDate = useCallback((value: string) => formatChatDateTime(value, dateFormatters), [dateFormatters]);
  const formatTimelineTime = useCallback((value: string) => formatChatTimelineTime(value, dateFormatters), [dateFormatters]);

  return (
    <>
      <section hidden={!isVisible} className="context-pane chat-list-pane" aria-label={t(isGroupMode ? 'group.selectGroup' : 'chat.selectAgent')}>
        {!activeAgent ? (
          <>
            <PaneHeader
              className="mobile-pane-header"
              title={t(isGroupMode ? 'nav.groups' : 'nav.chat')}
              actions={isGroupMode ? <IconButton variant="ghost" label={t('group.create')} onClick={() => { setEditingGroup(undefined); setGroupEditorOpen(true); }}><Plus size={17} /></IconButton> : undefined}
            />
<SearchInput value={agentFilter} onChange={setAgentFilter} placeholder={t(isGroupMode ? 'ux.searchGroups' : 'ux.searchAgents')} />
            <div className="list-stack">
              {isGroupMode && groupsError ? <div className="page-recovery" role="alert"><span>{groupsError}</span><Button onClick={() => setGroupsReload((value) => value + 1)}>{t('common.retry')}</Button></div> : null}
              {isGroupMode && groupsLoading ? <p role="status">{t('sidebar.loading')}</p> : null}
              {!isGroupMode && agents.length === 0 ? (
                <div className="list-empty-action">
                  <p className="muted centered">{t('agentConfig.noAgents')}</p>
                  <Button variant="primary" type="button" onClick={onCreateAgent} icon={<Plus size={16} />}>
                    {t('agentConfig.create')}
                  </Button>
                </div>
              ) : null}
              {!isGroupMode ? sortedAgents.filter((agent) => `${agentDisplayName(agent, t)} ${agent.description}`.toLocaleLowerCase().includes(agentFilter.trim().toLocaleLowerCase())).map((agent) => (
                <AgentListItem
                  key={agent.id}
                  agent={agent}
                  unreadCount={unreadConversationIdsByAgent[agent.id]?.length ?? 0}
                  onClick={() => handleAgentSelect(agent.id)}
                />
              )) : null}
              {isGroupMode && groups.length === 0 && !groupsError && !groupsLoading ? <div className="list-empty-action"><p className="muted centered">{t('group.empty')}</p><Button variant="secondary" icon={<Plus size={15} />} onClick={() => { setEditingGroup(undefined); setGroupEditorOpen(true); }}>{t('group.create')}</Button></div> : null}
              {isGroupMode ? groups.filter((group) => group.name.toLocaleLowerCase().includes(agentFilter.trim().toLocaleLowerCase())).map((group) => <ListItem key={group.id} title={<span className="agent-list-title"><span>{group.name}</span>{unreadConversationIdsByAgent[`group:${group.id}`]?.length ? <span className="unread-count-badge">{unreadConversationIdsByAgent[`group:${group.id}`].length}</span> : null}</span>} subtitle={group.active_task_count ? t('group.activeCount', { count: group.active_task_count }) : t('group.memberCount', { count: group.member_ids.length + 1 })} trailing={group.active_task_count ? <LoaderCircle size={15} className="is-spinning" /> : undefined} leading={<GroupAvatar group={group} agents={agents} count={group.member_ids.length + 1} />} onClick={() => setActiveGroupId(group.id)} />) : null}
            </div>
          </>
        ) : (
          <>
            <PaneHeader
              className="conversation-pane-header"
              title={activeGroup?.name ?? agentDisplayName(activeAgent, t)}
              leading={(
                <IconButton variant="ghost" type="button" onClick={handleBackToAgents} label={t(isGroupMode ? 'group.selectGroup' : 'chat.selectAgent')}>
                  <ArrowLeft size={17} />
                </IconButton>
              )}
              actions={(
                <IconButton variant="ghost" type="button" onClick={handleNewConversation} label={t('conversation.create')}>
                  <Plus size={17} />
                </IconButton>
              )}
            />
            <SearchInput ref={conversationSearchRef} value={conversationFilter} onChange={setConversationFilter} placeholder={t('conversation.search')} label={t('conversation.search')} />
            <div className="list-stack conversation-list">
              {isLoadingConversations && conversations.length === 0 ? (
                <p className="muted centered conversation-list-state" role="status">{t('conversation.loading')}</p>
              ) : null}
              {conversationsError ? (
                <div className="conversation-list-state conversation-list-error" role="alert">
                  <strong>{t('conversation.loadFailed')}</strong>
                  <span>{conversationsError}</span>
                  <Button variant="secondary" type="button" onClick={() => void loadConversationsForAgent(activeScopeId)}>
                    {t('common.retry')}
                  </Button>
                </div>
              ) : null}
              {!isLoadingConversations && !conversationsError && conversations.length === 0 ? (
                <div className="conversation-list-state list-empty-action">
                  <p className="muted centered">{t('conversation.empty')}</p>
                  <Button variant="secondary" type="button" onClick={handleNewConversation} icon={<Plus size={15} />}>
                    {t('conversation.create')}
                  </Button>
                </div>
              ) : null}
              {!isLoadingConversations
                && !conversationsError
                && conversations.length > 0
                && filteredConversations.length === 0 ? (
                  <p className="muted centered conversation-list-state">{t('conversation.noSearchResults')}</p>
                ) : null}
              {filteredConversations.map((conversation) => (
                <ConversationRow
                  key={conversation.id}
                  conversation={conversation}
                  active={conversation.id === activeConversationId}
                  isRunning={runningConversationIds.has(conversation.id) || Boolean(conversation.active_task_count)}
                  isUnread={unreadConversationIdsByAgent[activeScopeId]?.includes(conversation.id) ?? false}
                  unreadLabel={t('conversation.unread')}
                  formatDate={formatDate}
                  runStatusLabel={t('conversation.runStatus')}
                  deleteLabel={t('conversation.delete')}
                  pinLabel={conversation.is_pinned ? t('conversation.unpin') : t('conversation.pin')}
                  isPinning={pinningConversationIds.has(conversation.id)}
                  onSelect={handleConversationSelect}
                  onTogglePin={handlePinConversation}
                  onDelete={handleDeleteConversation}
                />
              ))}
            </div>
          </>
        )}
      </section>

      <section hidden={!isVisible} className="main-pane chat-area" aria-label={t(isGroupMode ? 'group.chatLabel' : 'chat.ariaLabel')}>
        <header className="chat-main-header">
          <WorkspaceReturn />
          <Button className="main-back-button" variant="ghost" type="button" onClick={onBackToList} icon={<ArrowLeft size={17} />} aria-label={t('common.back')} title={t('common.back')}>
            {t('common.back')}
          </Button>
          <div className="chat-main-identity">
            {isGroupMode ? <GroupAvatar group={activeGroup} agents={agents} count={activeGroup ? activeGroup.member_ids.length + 1 : undefined} /> : <MessageAvatar agent={activeAgent} settings={settings} isUser={false} />}
            <div>
              <div className="chat-main-title-row">
                <strong>{activeGroup?.name ?? (activeAgent ? agentDisplayName(activeAgent, t) : t(isGroupMode ? 'group.noGroup' : 'chat.noAgent'))}</strong>
                {activeGroup ? (
                  <IconButton size="sm"
                    className="chat-agent-settings-button"
                    variant="ghost"
                    type="button"
                    label={t('group.settings')}
                    onClick={() => {
                      setEditingGroup(activeGroup);
                      setGroupEditorOpen(true);
                    }}
                  >
                    <Settings2 size={16} />
                  </IconButton>
                ) : activeAgent ? (
                  <IconButton size="sm"
                    className="chat-agent-settings-button"
                    variant="ghost"
                    type="button"
                    label={t('chat.configureAgent')}
                    disabled={!modelTargetAgent || isSavingModel}
                    onClick={() => {
                      if (modelTargetAgent) onOpenAgentSettings(modelTargetAgent.id);
                    }}
                  >
                    <Settings2 size={16} />
                  </IconButton>
                ) : null}
              </div>
              <span>{activeConversation?.title ?? (activeAgent ? t('conversation.newTitle') : t(isGroupMode ? 'group.noGroupHint' : 'chat.noAgentHint'))}</span>
            </div>
          </div>
          {activeAgent ? (
            <div className="chat-header-controls">
              <div className="chat-model-control">
                <select
                  className="chat-model-select"
                  value={selectedModelValue || activeModelValue}
                  aria-label={t('chat.selectModel')}
                  aria-busy={isModelSavePending || isSavingModel}
                  disabled={
                    modelOptions.length === 0
                    || isSavingModel
                    || isSavingImageOptions
                    || isSending
                  }
                  title={t('chat.selectModel')}
                  onChange={(event) => void handleModelChange(event.target.value)}
                >
                  <option value="" disabled>{t('chat.selectModel')}</option>
                  {modelOptions.map((option) => (
                    <option key={option.value} value={option.value}>{option.label}</option>
                  ))}
                </select>
                {isModelSavePending || isSavingModel ? <span role="status">{t('common.saving')}</span> : null}
              </div>
            </div>
          ) : null}
          {isComposerDisabled && activeAgent && visibleMessages.length > 0 ? <div className="configuration-required" role="status"><p>{t(!hasProvider ? 'ux.configureProviderFirst' : 'ux.chooseModelFirst')}</p><Button onClick={!hasProvider ? onOpenProviderSettings : () => { if (modelTargetAgent) onOpenAgentSettings(modelTargetAgent.id); }}>{t(!hasProvider ? 'agentConfig.configureProvider' : 'chat.configureAgent')}</Button></div> : null}
        </header>
        <HtmlPreviewProvider>
          <MessageList
            ref={messageListRef}
            conversationId={activeConversationId}
            messages={visibleMessages}
            activeAgent={activeAgent}
            agents={agents}
            emptyTitle={isComposerDisabled && activeAgent ? t(!hasProvider ? 'agentConfig.configureProvider' : 'chat.selectModel') : isGroupMode && !activeGroup ? t('group.noGroup') : undefined}
            emptyDescription={isComposerDisabled && activeAgent ? t(!hasProvider ? 'ux.configureProviderFirst' : 'ux.chooseModelFirst') : isGroupMode && !activeGroup ? (
              <span className="empty-state-no-agent-hint">
                <ArrowLeft size={18} aria-hidden="true" />
                <span>{t('group.noGroupHint')}</span>
              </span>
            ) : undefined}
            emptyAction={isComposerDisabled ? <Button variant="primary" onClick={!activeAgent ? (isGroupMode ? () => { setEditingGroup(undefined); setGroupEditorOpen(true); } : onCreateAgent) : !hasProvider ? onOpenProviderSettings : () => { if (modelTargetAgent) onOpenAgentSettings(modelTargetAgent.id); }}>{t(!activeAgent ? (isGroupMode ? 'group.create' : 'agentConfig.create') : !hasProvider ? 'agentConfig.configureProvider' : 'chat.configureAgent')}</Button> : undefined}
            emptyIcon={isGroupMode && !activeGroup ? <Users size={34} /> : undefined}
            groupTasks={activeGroup ? groupTasks : undefined}
            onInspectGroupTask={setInspectedTask}
            onCancelGroupTask={(task) => void handleCancelGroupTask(task)}
            settings={settings}
            isLoading={isLoadingChat}
            hasOlderMessages={hasOlderMessages}
            isLoadingOlderMessages={isLoadingOlderMessages}
            isSending={isSending}
            isCompressing={isCompressing}
            supportsImages={supportsImages || supportsImageGeneration}
            supportsImageMasks={supportsImageGeneration}
            runPhase={runPhase}
            retryStatus={retryStatus}
            planModeEvent={planModeEvent}
            planModePending={planModePending}
            planModeAnswersByCallId={planModeAnswersByCallId}
            onPlanModeAnswer={answerPlanModeQuestion}
            onPlanModeExecute={executePlanMode}
            onPlanModeRevise={revisePlanMode}
            timelineMessageIndexes={timelineMessageIndexes}
            onLoadOlder={handleLoadOlderMessages}
            onRestart={handleRestartMessage}
            onEditImage={handleReferenceImage}
            onApproveToolCall={handleApproveToolCall}
            mcpServers={mcpServers}
            onActiveTimelineMessageChange={setActiveTimelineMessageIndex}
            formatTimelineTime={formatTimelineTime}
          />
        </HtmlPreviewProvider>

        {timelineItems.length > 1 ? (
          <MessageTimeline
            items={timelineItems}
            activeMessageIndex={activeTimelineMessageIndex}
            label={t('chat.timeline')}
            onSelect={handleTimelineSelect}
          />
        ) : null}

        <div hidden={!activeAgent} className={`chat-composer-stack${showTaskPlanPanel ? ' has-task-plan' : ''}`}>
          {activeGroup ? <GroupCollaborationPanel tasks={groupTasks} agents={agents} onInspect={setInspectedTask} onCancel={(task) => void handleCancelGroupTask(task)} onStop={() => void handleStopGroup()} /> : null}
          {showTaskPlanPanel ? (
            <TaskPlanPanel
              plans={taskPlans}
              isLoading={isTaskPlanLoading}
              isOpen={isTaskPlanOpen}
              onToggle={() => setIsTaskPlanOpen((current) => !current)}
              t={t}
            />
          ) : null}
          <QueuedMessages
            queuedMessages={allQueuedMessages}
            onEditQueuedMessage={handleEditQueuedMessage}
            onMoveQueuedMessage={handleMoveQueuedMessage}
            onRemoveQueuedMessage={handleRemoveQueuedMessage}
            onSteerQueuedMessage={handleSteerQueuedMessage}
          />
          <ChatComposer
            ref={composerRef}
            disabled={isComposerDisabled}
            placeholder={composerPlaceholder}
            inputLabel={composerInputLabel}
            draftKey={`${activeScopeId || 'none'}:${activeConversationId || 'new'}`}
            mentionMembers={activeGroup ? agents.filter((agent) => activeGroup.member_ids.includes(agent.id)) : undefined}
            isSending={isSending}
            isSavingModel={isSavingModel}
            isModelSavePending={isModelSavePending || isSavingImageOptions}
            supportsImages={supportsImages}
            supportsImageGeneration={supportsImageGeneration}
            generationMode={effectiveGenerationMode}
            imageOptions={imageOptionsDraft}
            imageSizeControlKey={targetModelId ?? ''}
            isSavingImageOptions={isSavingImageOptions}
            onImageOptionsChange={handleImageOptionsChange}
            supportsThinking={supportsThinking}
            thinkingLevel={thinkingLevel}
            onThinkingLevelChange={handleThinkingLevelChange}
            usage={conversationUsage}
            contextSize={activeModelConfig?.context_size ?? 128000}
            onUnsupportedImage={handleUnsupportedImage}
            onSend={handleSendMessage}
            onSteer={handleSteerMessage}
            onStop={activeGroup ? () => void handleStopGroup() : cancelActiveSend}
            shortcutItems={shortcutItems}
            planMode={planMode}
            onPlanModeChange={handlePlanModeChange}
            goalMode={goalMode}
            goalLoopIterations={settings.goal_loop_iterations ?? 10000}
            onGoalModeChange={handleGoalModeChange}
            terminalPermissionMode={agentTools?.effective.terminal.permission_mode}
            terminalPermissionIsInherited={agentTools?.overrides.terminal.permission_mode === undefined}
            isSavingTerminalPermission={isSavingTerminalPermission}
            onTerminalPermissionModeChange={handleTerminalPermissionModeChange}
            onCompress={() => void handleCompress()}
            isCompressing={isCompressing}
          />
        </div>
      </section>
      <GroupEditor onCreateAgent={onCreateAgent} open={isGroupMode && groupEditorOpen} group={editingGroup} agents={agents} onClose={() => setGroupEditorOpen(false)} onSaved={(group) => { setGroups((current) => [group, ...current.filter((item) => item.id !== group.id)]); setActiveGroupId(group.id); }} onDelete={editingGroup ? () => void handleDeleteGroup() : undefined} />
      <GroupTaskDialog
        open={isGroupMode}
        task={inspectedTask}
        agents={agents}
        onClose={() => setInspectedTask(null)}
        onOpenHistory={(task) => {
          setInspectedTask(null);
          if (onOpenConversation) onOpenConversation(task.agent_id, task.child_conversation_id);
          else {
            onAgentChange(task.agent_id);
            setPendingChildConversationId(task.child_conversation_id);
          }
        }}
        onRetry={(task) => {
          void retryGroupCoordinator(task.conversation_id, task.id)
            .then(() => setInspectedTask(null))
            .catch((error: unknown) => toast.error(conversationActionError(error)));
        }}
      />
    </>
  );
}

function normalizeModelProviderId(providerId: string): string {
  return providerId === EMPTY_PROVIDER_ID ? '' : providerId;
}

