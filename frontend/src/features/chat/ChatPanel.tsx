import { countUnreadConversations } from '../../hooks/conversationStorage';
import type { ActivitySnapshot } from '../../hooks/useAgentActivity';
import { normalizeModelProviderId } from '../../utils/modelProvider';
import { WorkspaceReturn } from '../../components/layout/WorkspaceNavigation';
import { useRef, useEffect, useCallback, useMemo, useState } from 'react';
import {
  ArrowLeft,
  Brain,
  SlidersHorizontal,
  Check,
  Plus,
  Settings,
  Users,
  LoaderCircle,
} from 'lucide-react';
import type {
  Agent,
  AppSettings,
  TaskWorkspaceView,
  Conversation,
  ChatGroup,
  GroupDispatch,
  ImageAttachment,
  ModelProvider,
  ThinkingLevel,
  UiMessageItem,
  UpdateAgentPayload,
  ChatShortcutAction,
  ChatChannel,
} from '../../types';
import { readConversationRevisions, listGroups, listChannels, deleteGroup, cancelGroupTask, stopGroupConversation, retryGroupCoordinator, removeChannelQueuedMessage, steerChannelQueuedMessage, saveQuickNote, readTask as readTaskRequest, runTask as runTaskRequest } from '../../api';
import { GroupEditor, GroupAvatar, GroupCollaborationPanel, GroupTaskDialog } from './GroupChat';
import { approveToolCall, compressConversationContext } from '../../api';
import { useGroupSync } from './useGroupSync';
import { ConversationIllustration, PromptStarters } from './ChatStart';
import { useDelegations } from './useDelegations';
import { useChatTools } from './useChatTools';
import { readPlanMode, writePlanMode } from './planModeStorage';
import { createTimelineSelector } from './messageTimelineItems';
import { pollWhileVisible, usePolling } from '../../hooks/usePolling';
import { useI18n } from '../../i18n';
import { DEFAULT_CONTEXT_SIZE } from '../../modelDefaults';
import { useConversations, usePageVisibility } from '../../hooks';
import { AUTO_SAVE_DELAY_MS } from '../../hooks/useSerializedAutoSave';
import { AgentListItem, useAgentList, agentDisplayName } from '../../components/AgentListItem';
import { UnreadCountBadge } from '../../components/UnreadCountBadge';
import { Button, IconButton, ListItem, PaneHeader, SearchInput, useDismissiblePopover, useFeedback } from '../../components/ui';
import { Menu } from '../../components/ui/Menu';
import {
  ChatComposer,
  QueuedMessages,
  type ChatComposerHandle,
  type QueuedChatMessage,
  type QueuedMessageMoveDirection,
} from './ChatComposer';
import { ConversationRow } from './ConversationRow';
import { TaskPlanPanel } from './TaskPlanPanel';
import { parsePlanModeInteraction } from './planModeProtocol';
import { useTaskPlans } from './useTaskPlans';
import { shouldShowTaskPlanPanel } from './taskPlanSync';
import { MessageAvatar, MessageList, type MessageListHandle } from './MessageList';
import { MessageTimeline } from './MessageTimeline';
import { materializeImageAttachment } from './imageAttachments';
import { userErrorMessage } from '../../utils/userError';
import { compareNames, sortByName } from '../../utils/sort';
import { createChatDateFormatters, formatChatDateTime, formatChatTimelineTime } from './chatDateFormat';
import { readPersistedActiveGroupId, writePersistedActiveGroupId } from '../../utils/navigationState';
import { HtmlPreviewProvider } from './HtmlPreviewProvider';
import { collectPlanModeAnswers, findPendingPlanInteraction } from '../../hooks/conversationMessages';

interface ChatPanelProps {
  agents: Agent[];
  providers: ModelProvider[];
  isVisible: boolean;
  mainPaneVisible?: boolean;
  mode?: 'agents' | 'groups';
  activeAgentId: string;
  onAgentChange: (id: string) => void;
  onAgentEdit: (id: string, payload: UpdateAgentPayload) => Promise<Agent>;
  onOpenAgentSettings: (id: string) => void;
  onOpenMain: () => void;
  onBackToList: () => void;
  onCreateAgent: () => void;
  onOpenProviderSettings?: () => void;
  settings: AppSettings;
  openConversationId?: string;
  openGroupId?: string;
  onConversationOpened?: () => void;
  onGroupOpened?: () => void;
  latestConversationUpdatedAtByAgent: Record<string, string>;
  onActivitySnapshot?: (snapshot: ActivitySnapshot) => void;
  agentsLoaded?: boolean;
  onAgentActivity: (agentId: string) => void;
  onUnreadCountChange: (count: number) => void;
  onGroupUnreadCountChange?: (count: number) => void;
  onOpenConversation?: (agentId: string, conversationId: string) => void;
  onOpenTasks?: (view?: TaskWorkspaceView) => void;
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

const EMPTY_MESSAGES: UiMessageItem[] = [];
const THINKING_LEVEL_STORAGE_KEY = 'weiagent-thinking-levels';
const DEFAULT_THINKING_LEVEL: ThinkingLevel = 'high';
const THINKING_LEVELS: ThinkingLevel[] = ['off', 'low', 'medium', 'high', 'x_high', 'max'];

function isThinkingLevel(value: unknown): value is ThinkingLevel {
  return value === 'off'
    || value === 'low'
    || value === 'medium'
    || value === 'high'
    || value === 'x_high'
    || value === 'max';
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
  mainPaneVisible = true,
  mode = 'agents',
  activeAgentId,
  onAgentChange,
  onAgentEdit,
  onOpenAgentSettings,
  onOpenMain,
  onBackToList,
  onCreateAgent,
  onOpenProviderSettings,
  settings,
  openConversationId,
  openGroupId,
  onConversationOpened,
  onGroupOpened,
  latestConversationUpdatedAtByAgent,
  onAgentActivity,
  onActivitySnapshot,
  agentsLoaded = true,
  onUnreadCountChange,
  onGroupUnreadCountChange,
  onOpenConversation,
  onOpenTasks,
}: ChatPanelProps) {
  const { t, locale } = useI18n();
  const { confirm, toast } = useFeedback();
  const [groupsError, setGroupsError] = useState('');
  const [groupsReload, setGroupsReload] = useState(0);
  const [agentFilter, setAgentFilter] = useState('');
  const [groupFilter, setGroupFilter] = useState('');
  const [groupsLoading, setGroupsLoading] = useState(true);
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [activeGroupId, setActiveGroupId] = useState(readPersistedActiveGroupId);
  const [groupEditorOpen, setGroupEditorOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<ChatGroup | undefined>();
  const [pendingGoalMode, setPendingGoalMode] = useState(false);
  const [pendingChildConversationId, setPendingChildConversationId] = useState('');
  const isPageVisible = usePageVisibility();
  const transcriptVisible = isVisible && mainPaneVisible && isPageVisible;
  const isGroupMode = mode === 'groups';
  const activeGroup = isGroupMode ? groups.find((group) => group.id === activeGroupId) : undefined;
  const coordinator = agents.find((agent) => agent.id === activeGroup?.coordinator_agent_id);
  // A restored ID can arrive before the agent list. Wait so the first
  // foreground load and the badge poll can share the same request.
  const activeScopeId = isGroupMode
    ? activeGroup ? `group:${activeGroup.id}` : ''
    : agentsLoaded || agents.length > 0 ? activeAgentId : '';
  const hasActiveGroup = Boolean(activeGroup);
  const toolsAgentId = isGroupMode ? coordinator?.id ?? '' : activeScopeId;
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
    transcriptVisible,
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
  const [modelOptionsOpen, setModelOptionsOpen] = useState(false);
  const [thinkingOpen, setThinkingOpen] = useState(false);
  const [modelSelection, setModelSelection] = useState({ agentId: '', value: '' });
  const [isModelSavePending, setIsModelSavePending] = useState(false);
  const [isSavingModel, setIsSavingModel] = useState(false);
  const thinkingRef = useDismissiblePopover<HTMLDivElement>(thinkingOpen, () => setThinkingOpen(false));
  const [conversationFilter, setConversationFilter] = useState('');
  const [pinningConversationIds, setPinningConversationIds] = useState<Set<string>>(() => new Set());
  const [activeTimelineMessageIndex, setActiveTimelineMessageIndex] = useState<number | null>(null);
  const {
    mcpServers, agentTools, shortcutItems, isSavingTerminalPermission, handleTerminalPermissionModeChange,
  } = useChatTools(toolsAgentId, hasActiveGroup);
  const [isCompressing, setIsCompressing] = useState(false);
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
  const channelQueuedMessages = useMemo<QueuedChatMessage[]>(() => channels.flatMap((channel) => {
    const items = channel.inbound_queue?.items ?? [];
    return items
      .filter((item) => item.conversation_id === activeConversationId
        || (item.conversation_id == null && channel.conversation_id === activeConversationId))
      .map((item) => ({
        id: `${channel.kind}:${channel.id}:${item.key}`,
        content: item.preview,
        attachmentCount: item.attachment_count,
        source: channel.kind,
        channelId: channel.id,
        channelKey: item.key,
      }));
  }), [activeConversationId, channels]);
  const allQueuedMessages = useMemo<QueuedChatMessage[]>(
    () => [
      ...pendingMessages.map((message) => ({ ...message, source: 'web' as const })),
      ...channelQueuedMessages,
    ],
    [pendingMessages, channelQueuedMessages],
  );

  const conversationSearchRef = useRef<HTMLInputElement>(null);
  const messageListRef = useRef<MessageListHandle>(null);
  const composerRef = useRef<ChatComposerHandle>(null);
  const modelSaveTimerRef = useRef<number | undefined>(undefined);
  const modelSaveRequestRef = useRef(0);
  const pendingModelSaveRef = useRef<PendingModelSave | null>(null);
  const autoModelSelectionKeyRef = useRef<string | null>(null);
  const onAgentEditRef = useRef(onAgentEdit);
  onAgentEditRef.current = onAgentEdit;

  const activeAgent = isGroupMode ? coordinator : agents.find((agent) => agent.id === activeAgentId);
  const filteredAgents = useAgentList(agents, latestConversationUpdatedAtByAgent, agentFilter);
  const targetFilter = isGroupMode ? groupFilter : agentFilter;
  const setTargetFilter = isGroupMode ? setGroupFilter : setAgentFilter;
  const groupQuery = groupFilter.trim().toLocaleLowerCase();
  const filteredGroups = useMemo(() => groupQuery
    ? groups.filter((group) => group.name.toLocaleLowerCase().includes(groupQuery))
    : groups, [groups, groupQuery]);
  const mentionMembers = useMemo(() => {
    if (!activeGroup) return;
    const members = new Set(activeGroup.member_ids);
    return agents.filter((agent) => members.has(agent.id));
  }, [activeGroup, agents]);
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
  const imageGenerationEnabled = Boolean(agentTools?.effective.image_generation.enabled);
  const codingConfig = agentTools?.effective.coding_agent;
  const canDelegateImages = !planMode && Boolean(codingConfig?.enabled && codingConfig.mcp_server_id);
  const supportsImages = activeModelConfig?.multimodal === true || imageGenerationEnabled || canDelegateImages;
  const supportsThinking = activeModelConfig?.thinking === true;
  const preferredThinkingLevel = activeScopeId
    ? thinkingLevelsByAgent[activeScopeId] ?? DEFAULT_THINKING_LEVEL
    : DEFAULT_THINKING_LEVEL;
  const thinkingLevel = supportsThinking ? preferredThinkingLevel : 'off';
  useEffect(() => {
    setPlanMode(readPlanMode(activeScopeId, activeConversationId));
  }, [activeConversationId, activeScopeId]);
  const modelOptions = useMemo<ModelOption[]>(() => sortByName(providers).flatMap((provider) =>
    provider.provider_type === 'openai_images' ? [] :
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
  const needsProvider = modelOptions.length === 0;
  const showSetup = activeAgent && isComposerDisabled && !isSending;
  const composerPlaceholder = !activeAgent
    ? t(isGroupMode ? 'group.noGroupHint' : 'chat.placeholderDisabled')
    : !hasProvider
      ? t('chat.placeholderNoProvider')
      : !hasModel
        ? t('chat.placeholderNoModel')
        : activeGroup ? t('group.placeholder') : t('chat.placeholder');
  const composerInputLabel = t('chat.messageLabel');
  const visibleMessages = activeAgent ? messages : EMPTY_MESSAGES;
  const persistedPlanInteraction = useMemo(
    () => findPendingPlanInteraction(visibleMessages),
    [visibleMessages],
  );
  const planModeAnswersByCallId = useMemo(
    () => collectPlanModeAnswers(visibleMessages),
    [visibleMessages],
  );
  const planModeEvent = useMemo(() => {
    if (!planMode) return null;
    const interaction = parsePlanModeInteraction(planModeInteraction)
      ?? planModeStreamingInteraction
      ?? (isSending ? null : parsePlanModeInteraction(persistedPlanInteraction));
    if (interaction) return interaction;
    return null;
  }, [isSending, persistedPlanInteraction, planMode, planModeInteraction, planModeStreamingInteraction]);
  const isTaskPlanningEnabled = Boolean(agentTools?.effective.task_planning.enabled);
  const taskPlan = useTaskPlans(activeConversationId, messages, isVisible && isTaskPlanningEnabled, isSending);
  const showTaskPlanPanel = shouldShowTaskPlanPanel({
    hasActiveConversation: Boolean(activeConversationId),
    taskPlanningEnabled: isTaskPlanningEnabled,
    planMode,
  });
  const activeConversation = activeAgent
    ? conversations.find((conversation) => conversation.id === activeConversationId)
    : undefined;
  const goalMode = activeConversation?.goal_mode ?? (activeConversationId ? false : pendingGoalMode);
  const conversationBelongsToActiveScope = Boolean(activeConversation) && conversationsScopeId === activeScopeId;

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

  const filteredConversations = useMemo(() => {
    const query = conversationFilter.trim().toLowerCase();
    if (!query) return conversations;
    return conversations.filter((conversation) =>
      conversation.title.toLowerCase().includes(query),
    );
  }, [conversations, conversationFilter]);
  const dateFormatters = useMemo(() => createChatDateFormatters(locale), [locale]);
  const selectTimeline = useMemo(() => createTimelineSelector(dateFormatters), [dateFormatters]);
  const timelineItems = useMemo(() => selectTimeline(visibleMessages), [selectTimeline, visibleMessages]);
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

  useEffect(() => {
    if (
      !soleModelOption
      || !modelTargetAgent
      || isSavingModel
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
    if (!isPageVisible || (!agents.length && !groups.length)) return;
    const knownIds = [...agents.map((agent) => agent.id), ...groups.map((group) => `group:${group.id}`)];
    const controller = new AbortController();
    const stop = pollWhileVisible(async () => {
      const revisions = await readConversationRevisions(controller.signal);
      if (controller.signal.aborted) return;
      // The revision endpoint covers every agent and group, even when the
      // hidden group picker has not fetched a newly created group yet.
      const scopes = Object.keys(revisions);
      const ids = scopes.length ? scopes : knownIds;
      const snapshot = await refreshUnreadState(ids, agentsLoaded && !groupsLoading && !groupsError, controller.signal, revisions);
      if (!controller.signal.aborted && snapshot) onActivitySnapshot?.(snapshot);
    }, 3000);
    return () => { controller.abort(); stop(); };
  }, [activeScopeId, agents, agentsLoaded, groups, groupsError, groupsLoading, isPageVisible, onActivitySnapshot, refreshUnreadState]);

  useEffect(() => {
    const counts = countUnreadConversations(unreadConversationIdsByAgent);
    onUnreadCountChange(counts.chat);
    onGroupUnreadCountChange?.(counts.groups);
  }, [onUnreadCountChange, onGroupUnreadCountChange, unreadConversationIdsByAgent]);

  useEffect(() => {
    if (!openGroupId) return;
    setActiveGroupId(openGroupId);
    onGroupOpened?.();
  }, [openGroupId, onGroupOpened]);

  useEffect(() => {
    if (!isVisible || !openConversationId || !activeScopeId) return;
    if (!conversations.some((conversation) => conversation.id === openConversationId)) return;
    markConversationRead(activeScopeId, openConversationId);
    selectConversation(openConversationId);
    onConversationOpened?.();
    onOpenMain();
  }, [activeScopeId, conversations, isVisible, markConversationRead, onConversationOpened, onOpenMain, openConversationId, selectConversation]);

  const groupVisible = isVisible && isPageVisible;
  const { groupTasks, inspectedTask, setInspectedTask, refreshGroupTasks } = useGroupSync({
    conversation: hasActiveGroup && conversationBelongsToActiveScope ? activeConversation : undefined,
    scopeId: activeScopeId,
    visible: groupVisible,
    isSending,
    isLoadingChat,
    loadMessages,
    resumeActiveRun,
  });

  const codingTrigger = useMemo(() => {
    let submitted = false;
    for (let i = visibleMessages.length - 1; i >= 0; --i) {
      const message = visibleMessages[i];
      if (message.role === 'user' && (submitted || message.shortcut_actions?.some(a => a.id === 't3_code_delegate'))) return message.id;
      if (message.blocks?.some(b => b.type === 'tool' && b.tool.name === 't3_code_delegate')) submitted = true;
    }
    return '';
  }, [visibleMessages]);
  const codingVisible = Boolean(groupVisible && activeConversationId && (codingTrigger || codingConfig?.enabled) && conversationBelongsToActiveScope);
  const coding = useDelegations(activeConversationId, codingVisible, codingTrigger, isSending);
  const syncedResults = useRef(new Set<string>());
  useEffect(() => {
    if (!codingVisible || isSending || isLoadingChat) return;
    const returned = coding.jobs.map(job => job.notified ? job.id : job.notice_id)
      .filter((id): id is string => Boolean(id && !syncedResults.current.has(id)));
    if (!returned.length) return;
    returned.forEach(id => syncedResults.current.add(id));
    if (returned.every(id => visibleMessages.some(m => m.id === id))) return;
    void loadMessages(activeConversationId, true).then(loaded => {
      if (loaded) return resumeActiveRun(activeConversationId, activeScopeId);
      return undefined;
    }).catch(cause => toast.error(conversationActionError(cause)));
  }, [coding.jobs, codingVisible, visibleMessages, isSending, isLoadingChat, activeConversationId, activeScopeId, loadMessages, resumeActiveRun, toast, conversationActionError]);

  // A direct chat stays mounted while hidden. Refresh its tail on return only
  // when a reply arrived elsewhere, preserving drafts and older pages.
  const hiddenUnread = useRef('');
  const activeUnread = unreadConversationIdsByAgent[activeScopeId]?.includes(activeConversationId);
  useEffect(() => {
    if (!transcriptVisible) {
      hiddenUnread.current = !hasActiveGroup && activeUnread ? activeConversationId : '';
      return;
    }
    const pending = hiddenUnread.current;
    hiddenUnread.current = '';
    if (!pending || pending !== activeConversationId || !conversationBelongsToActiveScope) return;
    void loadMessages(pending, true).then(loaded => {
      if (loaded) return resumeActiveRun(pending, activeScopeId);
      return undefined;
    }).catch(cause => toast.error(conversationActionError(cause)));
  }, [activeConversationId, activeScopeId, activeUnread, conversationActionError, conversationBelongsToActiveScope, hasActiveGroup, loadMessages, resumeActiveRun, toast, transcriptVisible]);

  const loadTranscript = conversationBelongsToActiveScope && (!hasActiveGroup || groupVisible);
  useEffect(() => {
    if (!activeConversationId || !loadTranscript) return;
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
  }, [activeScopeId, activeConversationId, loadTranscript, conversationActionError, loadMessages, resumeActiveRun, toast]);

  useEffect(() => {
    if (!pendingChildConversationId || !conversations.some((c) => c.id === pendingChildConversationId)) return;
    selectConversation(pendingChildConversationId);
    setPendingChildConversationId('');
    onOpenMain();
  }, [conversations, pendingChildConversationId, selectConversation, onOpenMain]);

  async function handleCancelGroupTask(task: GroupDispatch) {
    try {
      await cancelGroupTask(task.conversation_id, task.id);
      refreshGroupTasks();
    } catch (error) {
      toast.error(conversationActionError(error));
    }
  }

  async function handleStopGroup() {
    pendingMessages.forEach((message) => removePendingMessage(message.id));
    cancelActiveSend();
    try {
      await stopGroupConversation(activeConversationId);
      refreshGroupTasks();
    } catch (error) {
      toast.error(conversationActionError(error));
    }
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
    // selectConversation detaches only when moving to another conversation.
    if (conversationId !== activeConversationId) selectConversation(conversationId);
    onOpenMain();
  }, [activeConversationId, onOpenMain, selectConversation]);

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
      true,
      attachments,
      supportsThinking ? thinkingLevel : 'off',
      messageId,
      shortcutActions,
      planMode,
    );
  }, [
    activeAgent,
    activeScopeId,
    isSending,
    planMode,
    send,
    supportsThinking,
    thinkingLevel,
  ]);

  async function handleModelChange(value: string) {
    if (!modelTargetAgent || isSavingModel || isSending) return;
    setThinkingOpen(false);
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
      .then((conversation) => { if (conversation) onOpenMain(); })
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

  const handleTaskSlashCommand = useCallback((content: string): boolean => {
    const trimmed = content.trim();
    if (!trimmed.startsWith('/') || trimmed.startsWith('//')) return false;
    const split = trimmed.split(/\s+/);
    const command = (split[0] ?? '').toLowerCase();
    const args = trimmed.slice(command.length).trim();
    const taskSeq = args.replace(/^[#＃]+/, '').trim();
    if (command === '/tasks' || command === '/任务列表' || command === '/任务清单') {
      const requested = args.toLowerCase();
      if (['scheduled', 'scheduling', '定时任务'].includes(requested)) onOpenTasks?.('scheduled');
      else if (['memo', 'notes', '备忘录'].includes(requested)) onOpenTasks?.('notes');
      else if (requested === 'manual_with_runs' || requested === 'manual_without_runs') onOpenTasks?.(requested);
      else if (['paused', '已暂停'].includes(requested)) onOpenTasks?.('paused');
      else if (['ended', '已结束'].includes(requested)) onOpenTasks?.('ended');
      else if (['automatic', '自动执行'].includes(requested)) onOpenTasks?.('automatic');
      else onOpenTasks?.('manual');
      return true;
    }
    if (command === '/memos' || command === '/备忘录') {
      onOpenTasks?.('notes');
      return true;
    }
    if (['/memo', '/备忘', '/task', '/任务'].includes(command)) {
      if (!args) {
        toast.error(t('quickNotes.usage'));
        return true;
      }
      void saveQuickNote({ title: '', content: args, group_id: null })
        .then(() => toast.success(t('quickNotes.saved')))
        .catch((error: unknown) => toast.error(error instanceof Error ? error.message : t('quickNotes.saveFailed')));
      return true;
    }
    if (command === '/run' || command === '/执行') {
      if (!taskSeq) {
        toast.error(t('tasks.commandIdRequired'));
        return true;
      }
      void readTaskRequest(taskSeq)
        .then((task) => {
          return runTaskRequest(String(task.seq), {});
        })
        .then(() => toast.success(t('tasks.runStarted')))
        .catch((error: unknown) => toast.error(error instanceof Error ? error.message : t('tasks.runFailed')));
      return true;
    }
    return false;
  }, [onOpenTasks, t, toast]);

  const handleSendMessage = useCallback((
    content: string,
    attachments: ImageAttachment[],
    shortcutActions: ChatShortcutAction[],
    requestedPlanMode = false,
    mentionAgentIds?: string[],
    requestedGoalMode = false,
  ) => {
    if (handleTaskSlashCommand(content)) return;
    if (
      !activeAgent
      || isModelSavePending
      || isSavingModel
    ) return;
    const thinking = supportsThinking ? thinkingLevel : 'off';
    if (isSending) {
      enqueueMessage(content, activeScopeId, true, attachments, thinking, shortcutActions, requestedPlanMode, mentionAgentIds, requestedGoalMode || goalMode);
    } else {
      void send(content, activeScopeId, true, attachments, thinking, undefined, shortcutActions, requestedPlanMode, mentionAgentIds, requestedGoalMode || goalMode);
    }
    onAgentActivity(activeScopeId);
  }, [
    activeAgent,
    activeScopeId,
    isModelSavePending,
    isSavingModel,
    isSending,
    enqueueMessage,
    goalMode,
    handleTaskSlashCommand,
    onAgentActivity,
    send,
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
      handleSendMessage(content, attachments, []);
      return;
    }
    void steerActiveRun(content, attachments);
  }, [handleSendMessage, hasActiveRun, steerActiveRun]);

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
      planMode: true,
    });
    window.setTimeout(() => {
      const input = document.querySelector<HTMLTextAreaElement>('.composer-box textarea');
      input?.form?.requestSubmit();
    }, 0);
  }, []);

  const handlePlanModeChange = useCallback((enabled: boolean) => {
    setPlanMode(enabled);
    writePlanMode(activeScopeId, activeConversationId, enabled);
  }, [activeConversationId, activeScopeId]);

  const executePlanMode = useCallback(() => {
    handlePlanModeChange(false);
    const content = `计划执行确认：${t('chat.planModeExecuteMessage')}`;
    composerRef.current?.restoreQueuedMessage({
      id: 'plan-execute',
      content,
      planMode: false,
    });
    window.setTimeout(() => {
      const input = document.querySelector<HTMLTextAreaElement>('.composer-box textarea');
      input?.form?.requestSubmit();
    }, 0);
  }, [handlePlanModeChange, t]);

  const revisePlanMode = useCallback(() => {
    composerRef.current?.restoreQueuedMessage({
      id: 'plan-revise',
      content: t('chat.planModeReviseMessage'),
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
    if (message.source === 'weixin' || message.source === 'feishu') return;
    movePendingMessage(message.id, direction);
  }, [movePendingMessage]);

  const handleRemoveQueuedMessage = useCallback((message: QueuedChatMessage) => {
    if ((message.source !== 'weixin' && message.source !== 'feishu') || !message.channelId || !message.channelKey) {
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
    if ((message.source !== 'weixin' && message.source !== 'feishu') || !message.channelId || !message.channelKey) {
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
      if (commandKey && event.key.toLowerCase() === 'k' && conversationSearchRef.current) {
        event.preventDefault();
        onBackToList();
        requestAnimationFrame(() => conversationSearchRef.current?.focus());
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
  }, [activeAgent, activeAgent?.id, activeConversation?.id, activeConversation?.message_count, handleNewConversation, isSending, isVisible, onBackToList]);

  const formatDate = useCallback((value: string) => formatChatDateTime(value, dateFormatters), [dateFormatters]);
  const modelSelect = (
    <div className="chat-model-control">
      {isModelSavePending || isSavingModel ? <span role="status">{t('common.saving')}</span> : null}
      <select
        className="chat-model-select"
        value={selectedModelValue || activeModelValue}
        aria-label={t('chat.selectModel')}
        aria-busy={isModelSavePending || isSavingModel}
        disabled={needsProvider || isSavingModel || isSending}
        title={t('chat.selectModel')}
        onChange={(event) => {
          void handleModelChange(event.target.value);
          setModelOptionsOpen(false);
        }}
      >
        <option value="" disabled>{t('chat.selectModel')}</option>
        {modelOptions.map((option) => <option key={option.value} value={option.value}>{option.label}</option>)}
      </select>
    </div>
  );
  const suggestedAgent = !isGroupMode && !activeAgent ? filteredAgents[0] : undefined;
  const hasTargets = (isGroupMode ? groups : agents).length > 0;
  const setupAction = needsProvider
    ? <Button variant="primary" onClick={onOpenProviderSettings} icon={<Plus size={17} />}>{t('agentConfig.configureProvider')}</Button>
    : modelSelect;
  function openGroupEditor() {
    setEditingGroup(undefined);
    setGroupEditorOpen(true);
  }

  const unreadIds = unreadConversationIdsByAgent[activeScopeId];
  const conversationRows = useMemo(() => {
    const unread = new Set(unreadIds);
    return filteredConversations.map((conversation) => (
      <ConversationRow
        key={conversation.id}
        conversation={conversation}
        active={conversation.id === activeConversationId}
        isRunning={runningConversationIds.has(conversation.id) || Boolean(conversation.active_task_count)}
        isUnread={unread.has(conversation.id)}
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
    ));
  }, [
    activeConversationId, formatDate, filteredConversations, handleConversationSelect,
    handleDeleteConversation, handlePinConversation, pinningConversationIds, runningConversationIds, t, unreadIds,
  ]);
  const formatTimelineTime = useCallback((value: string) => formatChatTimelineTime(value, dateFormatters), [dateFormatters]);

  if (!isVisible && !activeScopeId) return null;

  return (
    <>
      <section hidden={!isVisible} className="context-pane chat-list-pane" aria-label={t(isGroupMode ? 'group.selectGroup' : 'chat.selectAgent')}>
        {!activeAgent ? (
          <>
            <PaneHeader title={t(isGroupMode ? 'nav.groups' : 'nav.chat')} />
            {hasTargets && (
              <div className="chat-list-search">
                <SearchInput value={targetFilter} onChange={setTargetFilter} placeholder={t(isGroupMode ? 'ux.searchGroups' : 'ux.searchAgents')} />
                {isGroupMode && (
                  <IconButton variant="ghost" label={t('group.create')} onClick={openGroupEditor}>
                    <Plus size={17} />
                  </IconButton>
                )}
              </div>
            )}
            <div className="list-stack">
              {isGroupMode && groupsError ? <div className="page-recovery" role="alert"><span>{groupsError}</span><Button onClick={() => setGroupsReload((value) => value + 1)}>{t('common.retry')}</Button></div> : null}
              {hasTargets && targetFilter.trim() && !(isGroupMode ? filteredGroups : filteredAgents).length && (
                <div className="list-empty-action">
                  <p role="status">{t('ux.noMatches')}</p>
                  <Button onClick={() => setTargetFilter('')}>{t('ux.clearFilters')}</Button>
                </div>
              )}
              {isGroupMode && groupsLoading ? <p role="status">{t('sidebar.loading')}</p> : null}
              {!isGroupMode && agents.length === 0 ? (
                <div className="list-empty-action">
                  <p className="muted centered">{t('agentConfig.noAgents')}</p>
                  <Button className="chat-list-create" variant="primary" type="button" onClick={onCreateAgent} icon={<Plus size={16} />}>
                    {t('agentConfig.create')}
                  </Button>
                </div>
              ) : null}
              {!isGroupMode ? filteredAgents.map((agent) => (
                <AgentListItem
                  key={agent.id}
                  agent={agent}
                  unreadCount={unreadConversationIdsByAgent[agent.id]?.length ?? 0}
                  onClick={() => handleAgentSelect(agent.id)}
                />
              )) : null}
              {isGroupMode && groups.length === 0 && !groupsError && !groupsLoading ? <div className="list-empty-action"><p className="muted centered">{t('group.empty')}</p><Button className="chat-list-create" variant="primary" icon={<Plus size={15} />} onClick={openGroupEditor}>{t('group.create')}</Button></div> : null}
              {isGroupMode && filteredGroups.map((group) => {
                const unread = unreadConversationIdsByAgent[`group:${group.id}`]?.length ?? 0;
                const members = group.member_ids.length + 1;
                return (
                  <ListItem
                    key={group.id}
                    title={(
                      <span className="agent-list-title">
                        <span>{group.name}</span>
                        <UnreadCountBadge count={unread} />
                      </span>
                    )}
                    subtitle={group.active_task_count
                      ? t('group.activeCount', { count: group.active_task_count })
                      : t('group.memberCount', { count: members })}
                    trailing={group.active_task_count ? <LoaderCircle size={15} className="is-spinning" /> : undefined}
                    leading={<GroupAvatar group={group} agents={agents} count={members} />}
                    onClick={() => setActiveGroupId(group.id)}
                  />
                );
              })}
            </div>
          </>
        ) : (
          <>
            <PaneHeader
              className="conversation-pane-header"
              title={t(isGroupMode ? 'workspace.groupHistory' : 'workspace.directHistory')}
              description={activeGroup?.name ?? (activeAgent && agentDisplayName(activeAgent, t))}
              descriptionLines={1}
              leading={(
                <IconButton variant="ghost" type="button" onClick={handleBackToAgents} label={t(isGroupMode ? 'group.selectGroup' : 'chat.selectAgent')}>
                  <ArrowLeft size={17} />
                </IconButton>
              )}
            />
            <div className="conversation-launch">
              <Button variant="primary" onClick={handleNewConversation} icon={<Plus size={17} />} aria-label={t('conversation.create')}>
                {t('workspace.newChat')}
              </Button>
            </div>
            {conversations.length > 0 && (
              <SearchInput ref={conversationSearchRef} value={conversationFilter} onChange={setConversationFilter} placeholder={t('conversation.search')} label={t('conversation.search')} />
            )}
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
                <p className="muted centered conversation-list-state">{t('workspace.noHistory')}</p>
              ) : null}
              {!isLoadingConversations
                && !conversationsError
                && conversations.length > 0
                && filteredConversations.length === 0 ? (
                  <div className="list-empty-action">
                    <p role="status">{t('conversation.noSearchResults')}</p>
                    <Button onClick={() => setConversationFilter('')}>{t('ux.clearFilters')}</Button>
                  </div>
                ) : null}
              {conversationRows}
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
                <strong>{activeGroup?.name ?? (activeAgent ? agentDisplayName(activeAgent, t) : t(isGroupMode ? 'nav.groups' : 'nav.chat'))}</strong>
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
                    <Settings size={16} />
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
                    <Settings size={16} />
                  </IconButton>
                ) : null}
              </div>
              {activeAgent && <span>{activeConversation?.title ?? t('conversation.newTitle')}</span>}
            </div>
          </div>
          {activeAgent && !showSetup ? (
            <>
              <IconButton
                variant="ghost"
                className="chat-model-toggle"
                label={t('workspace.modelOptions')}
                aria-expanded={modelOptionsOpen}
                aria-controls="chat-model-options"
                onClick={() => setModelOptionsOpen(!modelOptionsOpen)}
              >
                <SlidersHorizontal size={18} />
              </IconButton>
              <div id="chat-model-options" className={`chat-header-controls${modelOptionsOpen ? ' is-expanded' : ''}`}>
              {modelSelect}
              {supportsThinking ? (
                <div className="thinking-control chat-thinking-control" ref={thinkingRef}>
                  <button
                    type="button"
                    className={`thinking-button chat-thinking-button${thinkingLevel !== 'off' ? ' is-active' : ''}`}
                    onClick={() => setThinkingOpen((open) => !open)}
                    disabled={isComposerDisabled || isSavingModel || isSending}
                    aria-expanded={thinkingOpen}
                    aria-haspopup="menu"
                    aria-label={t('chat.thinking')}
                    title={t('chat.thinking')}
                  >
                    <Brain size={16} aria-hidden="true" />
                    <span>
                      {t('chat.thinkingLevelLabel', {
                        level: t(`chat.thinkingLevel.${thinkingLevel}`),
                      })}
                    </span>
                  </button>
                  {thinkingOpen ? (
                    <Menu
                      className="thinking-menu chat-thinking-menu"
                      aria-label={t('chat.thinking')}
                      onClose={() => setThinkingOpen(false)}
                    >
                      {THINKING_LEVELS.map((level) => (
                        <button
                          key={level}
                          type="button"
                          role="menuitemradio"
                          aria-checked={thinkingLevel === level}
                          className={thinkingLevel === level ? 'is-selected' : ''}
                          onClick={() => {
                            handleThinkingLevelChange(level);
                            setThinkingOpen(false);
                          }}
                        >
                          <span>{t(`chat.thinkingLevel.${level}`)}</span>
                          {thinkingLevel === level ? <Check size={15} aria-hidden="true" /> : null}
                        </button>
                      ))}
                    </Menu>
                  ) : null}
                </div>
              ) : null}
              </div>
            </>
          ) : null}
        </header>
        <HtmlPreviewProvider>
          <MessageList
            ref={messageListRef}
            coding={coding}
            onContinueCoding={codingConfig?.enabled ? job => composerRef.current?.continueCoding(job) : undefined}
            conversationId={activeConversationId}
            messages={visibleMessages}
            activeAgent={activeAgent}
            agents={agents}
            emptyTitle={showSetup
              ? t(needsProvider ? 'workspace.connectTitle' : 'chat.selectModel')
              : activeAgent ? t('workspace.ready')
              : suggestedAgent ? t('workspace.chatWith', { name: agentDisplayName(suggestedAgent, t) })
              : isGroupMode ? t(hasTargets ? 'group.selectGroup' : 'group.create')
              : t(hasTargets ? 'ux.noMatches' : 'workspace.firstAgent')}
            emptyDescription={showSetup
              ? t(needsProvider ? 'workspace.connectHint' : 'workspace.chooseHint')
              : activeAgent ? t('workspace.readyHint')
              : !hasTargets ? t(isGroupMode ? 'workspace.groupIntro' : 'workspace.agentIntro')
              : isGroupMode ? (
                <span className="empty-state-no-agent-hint">
                  <ArrowLeft size={18} aria-hidden="true" />
                  <span>{t('group.noGroupHint')}</span>
                </span>
              ) : t('ux.chooseChatTarget')}
            emptyAction={!activeAgent ? (
              suggestedAgent ? (
                <Button variant="primary" onClick={() => { handleAgentSelect(suggestedAgent.id); onOpenMain(); }}>
                  {t('ux.startChat')}
                </Button>
              ) : (
                <Button variant="primary" onClick={isGroupMode ? openGroupEditor : onCreateAgent}>
                  {t(isGroupMode ? 'group.create' : 'agentConfig.create')}
                </Button>
              )
            ) : showSetup ? setupAction : (
              <PromptStarters onSelect={(text) => composerRef.current?.insertPrompt(text)} />
            )}
            emptyIcon={activeAgent ? <ConversationIllustration /> : isGroupMode ? <Users size={34} /> : undefined}
            groupTasks={activeGroup ? groupTasks : undefined}
            onInspectGroupTask={setInspectedTask}
            onCancelGroupTask={(task) => void handleCancelGroupTask(task)}
            settings={settings}
            isLoading={isLoadingChat}
            hasOlderMessages={hasOlderMessages}
            isLoadingOlderMessages={isLoadingOlderMessages}
            isSending={isSending}
            isCompressing={isCompressing}
            supportsImages={supportsImages}
            supportsImageMasks={false}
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
          {showSetup && visibleMessages.length > 0 && (
            <div className="configuration-required">
              <p>{t(needsProvider ? 'workspace.connectTitle' : 'workspace.chooseHint')}</p>
              {setupAction}
            </div>
          )}
          {activeGroup ? <GroupCollaborationPanel tasks={groupTasks} agents={agents} onInspect={setInspectedTask} onCancel={(task) => void handleCancelGroupTask(task)} onStop={() => void handleStopGroup()} /> : null}
          {!activeGroup && activeProvider?.provider_type === 'chatgpt_subscription' && (
            <div className="chatgpt-usage">
              {t('provider.chatgpt.using')}
              <a href="https://chatgpt.com/settings/usage" target="_blank" rel="noreferrer">{t('provider.chatgpt.manage')}</a>
            </div>
          )}
          {showTaskPlanPanel ? (
            <TaskPlanPanel
              plans={taskPlan.plans}
              isLoading={taskPlan.loading}
              isOpen={taskPlan.open}
              onToggle={() => taskPlan.setOpen((current) => !current)}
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
            mentionMembers={mentionMembers}
            isSending={isSending}
            isSavingModel={isSavingModel}
            isModelSavePending={isModelSavePending}
            supportsImages={supportsImages}
            usage={conversationUsage}
            contextSize={activeModelConfig?.context_size ?? DEFAULT_CONTEXT_SIZE}
            onUnsupportedImage={handleUnsupportedImage}
            onSend={handleSendMessage}
            onSteer={handleSteerMessage}
            onStop={activeGroup ? () => void handleStopGroup() : cancelActiveSend}
            shortcutItems={shortcutItems}
            codingConfig={codingConfig}
            codingJobs={coding.jobs}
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
