export type AppSettings = {
  host: string;
  port: number;
  log_level: string;
  avatar_icon: AvatarIcon;
  avatar_color: string;
  language: 'zh' | 'en';
  request_timeout_seconds: number;
  request_retry_attempts: number;
  /** Global auto-compact threshold shared by every model and agent. */
  context_compress_threshold_percent: number;
  /** Tool loop budget used while a conversation is in goal mode. */
  goal_loop_iterations: number;
  llm_log_enabled: boolean;
  conversation_title_provider_id: string | null;
  conversation_title_model_id: string | null;
};

export type ApiKeyStrategy = 'failover' | 'round_robin' | 'random';

export type ModelProvider = {
  id: string;
  provider_type: ProviderType;
  name: string;
  base_url: string;
  image_generation_url?: string | null;
  image_edit_url?: string | null;
  has_api_key: boolean;
  /** One masked entry per stored key, in pool order. */
  masked_api_keys: string[];
  /** Optional user-facing labels aligned with masked_api_keys. */
  api_key_labels?: string[];
  key_strategy: ApiKeyStrategy;
  models: string[];
  model_configs: ModelConfig[];
  extra_body: Record<string, unknown> | null;
  prompt_cache?: PromptCacheConfig;
  cache_capabilities?: ProviderCacheCapabilities | null;
  proxy_url?: string | null;
  created_at: string;
  updated_at: string;
};

export type ModelConfig = {
  model_id: string;
  multimodal: boolean;
  thinking: boolean;
  /** Context window size in tokens. Defaults to 256000 (256K). */
  context_size: number;
  input_price?: number;
  output_price?: number;
  cache_write_price?: number;
  cache_read_price?: number;
  image_options?: ImageModelConfig;
};

export type ImageModelConfig = {
  size?: string;
  quality?: string;
  n?: number;
  output_format?: string;
  output_compression?: number;
  background?: string;
  moderation?: string;
  style?: string;
  response_format?: string;
  input_fidelity?: string;
};

export type ProviderType =
  | 'openai_compatible'
  | 'openai_responses'
  | 'chatgpt_subscription'
  | 'anthropic_messages'
  | 'google_gemini'
  | 'openai_images';

export type ModelProviderPayload = {
  provider_type: ProviderType;
  name: string;
  base_url: string;
  image_generation_url?: string | null;
  image_edit_url?: string | null;
  /** Masked entries keep the stored key at that slot; plaintext entries are new keys. */
  api_keys: string[];
  /** Optional labels aligned with api_keys. */
  api_key_labels?: string[];
  key_strategy: ApiKeyStrategy;
  models: string[];
  model_configs: ModelConfig[];
  extra_body?: Record<string, unknown> | null;
  prompt_cache?: PromptCacheConfig;
  cache_capabilities?: ProviderCacheCapabilities | null;
  proxy_url?: string | null;
};

export type PromptCacheMode = 'disabled' | 'automatic' | 'explicit';

export type PromptCacheConfig = {
  mode: PromptCacheMode;
  use_stable_key: boolean;
  retention?: string | null;
  anthropic_ttl?: string | null;
  gemini_cached_content?: string | null;
};

export type ProviderCacheCapabilities = {
  automatic_prefix_cache: boolean;
  explicit_breakpoints: boolean;
  stable_cache_key: boolean;
  supports_cache_retention: boolean;
};

export type FetchProviderModelsPayload = {
  provider_type: ProviderType;
  base_url: string;
  image_generation_url?: string | null;
  image_edit_url?: string | null;
  api_key?: string;
  extra_body?: Record<string, unknown>;
  proxy_url?: string | null;
};

export type Agent = {
  id: string;
  name: string;
  description: string;
  model_provider_id: string;
  model_id: string;
  avatar_icon: AvatarIcon;
  avatar_color: string;
  is_builtin: boolean;
  created_at: string;
  updated_at: string;
};

export type AvatarIcon =
  | 'bot'
  | 'sparkles'
  | 'zap'
  | 'heart'
  | 'star'
  | 'smile'
  | 'crown'
  | 'brain'
  | 'compass';

export type AgentWorkspace = {
  personality: string;
  memory: string;
  instructions: string;
};

export type Conversation = {
  active_task_count?: number;
  id: string;
  agent_id: string;
  title: string;
  message_count: number;
  is_pinned: boolean;
  /** Keep working toward the current goal with the larger configured loop budget. */
  goal_mode?: boolean;
  created_at: string;
  updated_at: string;
};

export type ChatRole = 'user' | 'assistant' | 'tool';
export type ThinkingLevel = 'off' | 'low' | 'medium' | 'high' | 'x_high' | 'max';

export type ImageAttachment = {
  id: string;
  name: string;
  media_type: 'image/png' | 'image/jpeg' | 'image/webp' | 'image/gif' | 'image/svg+xml';
  is_mask?: boolean;
} & (
  | { source_type: 'base64'; data: string }
  | { source_type: 'url'; url: string }
  | { source_type: 'local'; path: string }
);

export type TokenUsage = {
  input_tokens: number;
  output_tokens: number;
  cache_write_tokens: number;
  cache_read_tokens: number;
  total_prompt_tokens?: number;
  uncached_input_tokens?: number;
  cache_hit_ratio?: number;
};

export type ModelUsage = TokenUsage & {
  estimated_context_tokens?: number;
  total_tokens: number;
  cost_usd?: number | null;
  image_count?: number;
  provider_id: string;
  model_id: string;
};

export type ConversationUsage = TokenUsage & {
  estimated?: boolean;
  context_size?: number;
  total_tokens: number;
  cost_usd?: number | null;
  image_count?: number;
};

export type ScheduledTask = {
  id: string;
  agent_id: string;
  group_id?: string | null;
  source_conversation_id: string | null;
  notify_channel_id: string | null;
  schedule_expr: string;
  timezone_offset: string;
  prompt: string;
  enabled: boolean;
  next_run_at: string;
  last_run_at: string | null;
  last_status: string | null;
  last_error: string | null;
  active_execution_id: string | null;
  latest_execution_conversation_id: string | null;
  created_at: string;
  updated_at: string;
};

export type ScheduledTaskExecution = {
  id: string;
  task_id: string;
  agent_id?: string;
  group_id?: string | null;
  conversation_id: string;
  scheduled_at: string;
  started_at: string | null;
  finished_at: string | null;
  status: string;
  error: string | null;
  trigger_type?: 'scheduled' | 'manual' | string;
  agent_name?: string | null;
  provider_name?: string | null;
  model_id?: string | null;
  output_preview?: string | null;
};

export type ConversationHeartbeat = {
  conversation_id: string;
  agent_id: string;
  interval_seconds: number;
  prompt: string;
  enabled: boolean;
  next_fire_at: string;
  pending: boolean;
  last_run_at: string | null;
  last_status: string | null;
  last_error: string | null;
};

export type ConversationHeartbeatExecution = {
  id: string;
  conversation_id: string;
  scheduled_at: string;
  started_at: string | null;
  finished_at: string | null;
  status: string;
  error: string | null;
  trigger_type?: 'scheduled' | 'manual' | string;
  agent_name?: string | null;
  provider_name?: string | null;
  model_id?: string | null;
  output_preview?: string | null;
};

export type ChatToolCall = {
  id: string;
  type: 'function';
  permission_mode?: 'request_approval' | 'full_access';
  started_at_ms?: number;
  function: {
    name: string;
    arguments: string;
  };
};

export type ChatShortcutKind = 'mcp' | 'skill' | 'builtin_tool';

export type ChatShortcutAction = {
  coding?: import('./toolTypes').CodingSelection;
  kind: ChatShortcutKind;
  id: string;
  name: string;
};

export type ContextCompactionEvent = {
  source: 'manual' | 'automatic';
  threshold_percent: number;
  before_tokens: number;
  after_tokens: number;
  created_at: string;
};

export type ChatSystemEvent = ContextCompactionEvent & {
  type: 'context_compacted';
};

export type ChatMessage = {
  id: string;
  agent_id: string;
  conversation_id: string;
  role: ChatRole;
  content: string;
  reasoning_content?: string;
  status?: 'done' | 'streaming' | 'failed';
  created_at: string;
  tool_calls?: ChatToolCall[];
  tool_call_id?: string;
  attachments?: ImageAttachment[];
  usage?: ModelUsage;
  shortcut_actions?: ChatShortcutAction[];
  system_event?: ChatSystemEvent;
};

export type ConversationMessagePage = {
  messages: ChatMessage[];
  next_cursor?: string | null;
  has_more: boolean;
  usage?: ConversationUsage;
};

export type UiMessage = ChatMessage & {
  clientId: string;
  /** Ordered visible segments inside one assistant bubble (same agent run). */
  blocks?: AssistantBlock[];
};

export type CreateAgentPayload = {
  name: string;
  description: string;
  model_provider_id: string;
  model_id: string;
  avatar_icon: AvatarIcon;
  avatar_color: string;
};

export type IpProxyProtocol = 'http' | 'https' | 'socks4' | 'socks5';
export type IpProxyStatus = 'unchecked' | 'available' | 'unavailable';
export type IpProxyQualityStatus = 'unchecked' | 'available' | 'error';

export type IpProxyQualityProbe = {
  status: IpProxyQualityStatus;
  latency_ms: number | null;
  error: string | null;
};

export type IpProxyQuality = {
  google: IpProxyQualityProbe;
  openai: IpProxyQualityProbe;
  anthropic: IpProxyQualityProbe;
  grok: IpProxyQualityProbe;
};

export type IpProxy = {
  id: string;
  name: string;
  url: string;
  protocol: IpProxyProtocol;
  enabled: boolean;
  is_pinned: boolean;
  status: IpProxyStatus;
  latency_ms: number | null;
  last_checked_at: string | null;
  last_error: string | null;
  ip_address: string | null;
  country: string | null;
  country_code: string | null;
  region: string | null;
  city: string | null;
  api_quality: IpProxyQuality;
  created_at: string;
  updated_at: string;
};

export type IpProxyPayload = {
  name: string;
  url: string;
  enabled: boolean;
  is_pinned?: boolean;
};

export type IpProxyImportEntry = {
  name?: string;
  url: string;
};

export type IpProxyImportResult = {
  imported_count: number;
  duplicate_count: number;
  invalid_count: number;
  proxies: IpProxy[];
};

export type UpdateAgentPayload = Partial<CreateAgentPayload>;

export type UpdateAgentWorkspacePayload = Pick<AgentWorkspace, 'personality' | 'memory' | 'instructions'>;

export type UpdateAgentProfilePayload = {
  agent: UpdateAgentPayload;
  workspace: UpdateAgentWorkspacePayload;
};

export type AgentProfile = {
  agent: Agent;
  workspace: AgentWorkspace;
};

export type CreateConversationPayload = {
  title?: string;
};

export type UpdateConversationPayload = {
  is_pinned: boolean;
  title?: string;
  goal_mode?: boolean;
};

export type ToolCallStatus = 'running' | 'pending_approval' | 'completed' | 'blocked' | 'rejected' | 'interrupted' | 'error';
export type AgentRunPhase = 'idle' | 'waiting_for_model' | 'compacting_context' | 'executing_tool' | 'waiting_for_approval';
export type AgentRunStatus = 'running' | 'completed' | 'failed' | 'cancelled';

export type AgentRun = {
  agent_id?: string | null;
  id: string;
  conversation_id: string;
  user_message_id?: string | null;
  status: AgentRunStatus;
  phase?: Exclude<AgentRunPhase, 'idle'> | null;
  latest_sequence: number;
  error?: string | null;
  created_at: string;
  finished_at?: string | null;
};

export type ToolResultData = {
  stdout?: string;
  stderr?: string;
  exit_code?: number;
  duration_ms?: number;
  process_id?: string;
  output_cursor?: number;
  message?: string;
  reason?: string;
  code?: string;
  /** Execution backend used for the terminal command. */
  runtime?: string;
  /** Resolved working directory used by the terminal command. */
  cwd?: string;
  /** Structured protocol payload preserved from MCP-backed tools. */
  structured_content?: unknown;
  /** Images returned by image-reading tools for direct rendering in chat. */
  attachments?: ImageAttachment[];
  is_error?: boolean;
};

export type ToolArguments = Record<string, unknown>;

export type ToolCallState = {
  call_id: string;
  name: string;
  arguments: ToolArguments;
  /** Raw JSON while the model is still assembling the tool call. */
  arguments_text?: string;
  phase?: 'generating_arguments' | 'executing';
  started_at_ms?: number;
  permission_mode?: 'request_approval' | 'full_access';
  status: ToolCallStatus;
  result?: ToolResultData;
};

export type AssistantBlock =
  /** Display-only reasoning; this UI block is never part of model context. */
  | { type: 'reasoning'; content: string }
  | { type: 'text'; content: string }
  | { type: 'tool'; tool: ToolCallState };

/** Chat timeline item: one bubble per message (tools nest inside assistant). */
export type UiMessageItem = UiMessage;

export type StreamEvent =
  | { event: 'user'; data: ChatMessage; sequence?: number }
  | { event: 'assistant'; data: ChatMessage; sequence?: number }
  | { event: 'context_usage'; data: { total_tokens: number; context_size: number; estimated: boolean }; sequence?: number }
  | { event: 'usage'; data: ModelUsage; sequence?: number }
  | { event: 'context_compacted'; data: ContextCompactionEvent; sequence?: number }
  | { event: 'delta'; data: string; sequence?: number }
  | { event: 'reasoning_delta'; data: string; sequence?: number }
  | { event: 'plan_mode_interaction'; data: { call_id: string; arguments: Record<string, unknown> }; sequence?: number }
  | { event: 'done'; data: string; sequence?: number }
  | { event: 'cancelled'; data: string; sequence?: number }
  | { event: 'error'; data: string; sequence?: number }
  | {
      event: 'phase';
      sequence?: number;
      data: {
        phase: Exclude<AgentRunPhase, 'idle'>;
        iteration: number;
        call_id?: string;
      };
    }
  | {
      event: 'retry';
      sequence?: number;
      data: {
        attempt: number;
        max_attempts: number;
        reason: string;
      };
    }
  | {
      event: 'tool_call_started';
      sequence?: number;
      data: {
        call_id: string;
        name: string;
        permission_mode: 'request_approval' | 'full_access';
      };
    }
  | {
      event: 'tool_call_args_delta';
      sequence?: number;
      data: {
        call_id: string;
        arguments: string;
      };
    }
  | {
      event: 'tool_call';
      sequence?: number;
      data: {
        call_id: string;
        name: string;
        arguments: ToolArguments;
        permission_mode: 'request_approval' | 'full_access';
      };
    }
  | { event: 'tool_result'; data: { call_id: string; result: ToolResultData & { status: ToolCallStatus } }; sequence?: number }
  | {
      event: 'approval_required';
      sequence?: number;
      data: {
        call_id: string;
        agent_id: string;
        command: string;
        approval_id: string;
        cwd?: string;
        runtime: string;
        permission: string;
        justification?: string;
        background: boolean;
      };
    };

export type NavKey = 'chat' | 'groups' | 'monitor' | 'agents' | 'tools' | 'skills' | 'memos' | 'tasks' | 'settings';

export type SettingsSection = 'runtime' | 'agent' | 'providers' | 'proxies' | 'channels';

export type MobileView = 'list' | 'main';

export type LlmLogEntry = {
  id: string;
  agent_name: string;
  agent_id?: string;
  conversation_id?: string;
  model_id: string;
  provider_name: string;
  created_at: string;
  raw_status?: number;
  first_token_ms?: number;
  duration_ms?: number;
  input_tokens?: number;
  output_tokens?: number;
  cache_write_tokens?: number;
  cache_read_tokens?: number;
  cost_usd?: number;
  error?: string;
  has_payload?: boolean;
  is_compaction: boolean;
};

export type LlmLogDetail = LlmLogEntry & {
  raw_request: string;
  raw_response?: string;
};

export type LlmLogAgentStat = {
  agent_key: string;
  agent_id?: string;
  agent_name: string;
  request_count: number;
  latest_at: string;
};

export type LlmLogModelStat = {
  model_key: string;
  provider_name: string;
  model_id: string;
  request_count: number;
  latest_at: string;
};

export type LlmLogSummary = {
  request_count: number;
  success_count: number;
  error_count: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  cost_usd: number;
};

export type LlmLogKindSummary = {
  all_count: number;
  compaction_count: number;
  regular_count: number;
};

export type LlmLogListPage = {
  items: LlmLogEntry[];
  total: number;
  offset: number;
  limit: number;
  agent_stats?: LlmLogAgentStat[];
  model_stats?: LlmLogModelStat[];
  summary?: LlmLogSummary;
  kind_summary?: LlmLogKindSummary;
};

export {
  MAX_WEB_SEARCH_KEYS_PER_SOURCE,
} from './toolTypes';
export type * from './toolTypes';

export type ChatGroup = {
  active_task_count?: number;
  id: string;
  name: string;
  coordinator_agent_id: string;
  member_ids: string[];
  created_at: string;
  updated_at: string;
};

export type GroupDispatch = {
  id: string;
  group_id: string;
  conversation_id: string;
  agent_id: string;
  child_conversation_id: string;
  prompt: string;
  attachments?: ImageAttachment[];
  direct: boolean;
  status: 'queued' | 'running' | 'replied' | 'processing' | 'done' | 'cancelled';
  outcome: 'completed' | 'blocked' | 'failed' | 'cancelled' | null;
  report: string | null;
  run_id: string | null;
  coordinator_run_id: string | null;
  coordinator_error?: string | null;
  phase?: string | null;
  child_user_message_id?: string | null;
  reported_at?: string | null;
  created_at: string;
  updated_at: string;
};

export type FeishuMember = {
  open_id: string;
  private: boolean;
  chats: string[];
  execute: boolean;
};

export type FeishuOptions = {
  members: FeishuMember[];
  notification_target: 'owner' | 'groups' | 'both';
  notification_chats: string[];
  group_mode: 'off' | 'fixed' | 'chat' | 'topic';
  allowed_chats: string[];
  chat_labels?: Record<string, string>;
  cards: boolean;
  progress: boolean;
  approvals: boolean;
  notifications: boolean;
  sessions: boolean;
  shortcuts: boolean;
};

export type ChatChannel = {
  id: string;
  kind: 'weixin' | 'feishu';
  configured?: boolean;
  feishu_app_id?: string | null;
  feishu_options?: FeishuOptions | null;
  notifications_enabled?: boolean;
  name: string;
  group_id?: string | null;
  agent_id?: string | null;
  agent_name?: string | null;
  conversation_id: string;
  enabled: boolean;
  status: string;
  last_error: string | null;
  connected: boolean;
  binding_valid: boolean;
  group_name: string | null;
  conversation_title: string | null;
  pending_messages: number;
  failed_messages: number;
  inbound_queue: {
    total: number;
    items: Array<{
      key: string;
      conversation_id: string | null;
      preview: string;
      attachment_count: number;
    }>;
  };
  qr_content: string | null;
  login_status: string | null;
  login_expires_at: string | null;
  binding_mode: 'self' | 'other' | null;
  auth_url: string | null;
  auth_status: number | null;
  verify_pin: boolean;
  last_received_at: string | null;
  last_sent_at: string | null;
};

export type ChatChannelPayload = Pick<ChatChannel, 'name' | 'agent_id' | 'group_id' | 'conversation_id' | 'enabled'> & { kind?: ChatChannel['kind'] };

export type ChannelConnectOptions = {
  bind_owner_mode?: 'self' | 'other';
  verify_pin?: boolean;
};

export type AssistantTaskStatus = 'open' | 'done';
export type AssistantTaskSource = 'web' | 'wechat' | 'agent' | 'api';
export type TaskKind = 'manual' | 'scheduled';
export type AssistantTaskView = TaskKind | 'manual_with_runs' | 'manual_without_runs' | 'paused' | 'ended' | 'automatic' | 'today' | 'all';

export type TaskRule =
  | { kind: 'once'; at: string }
  | { kind: 'interval'; seconds: number }
  | { kind: 'cron'; expression: string; timezone: string };

export type TaskSchedule = {
  rule: TaskRule;
  readonly enabled?: boolean;
  conversation_id: string | null;
  notify_channel_id: string | null;
  next_at?: string | null;
};

export type AssistantTask = {
  last_run?: Pick<AssistantTaskRun, 'started_at' | 'status'>;
  kind?: TaskKind;
  execution_conversation_id?: string | null;
  notify_channel_id?: string | null;
  schedule?: TaskSchedule | null;
  seq: number;
  title: string;
  notes: string;
  status: AssistantTaskStatus;
  source: AssistantTaskSource;
  source_conversation_id: string | null;
  source_channel_id: string | null;
  executor_agent_id: string | null;
  executor_group_id: string | null;
  default_instruction: string;
  completed_at: string | null;
  created_at: string;
  updated_at: string;
};

export type AssistantTaskRun = {
  trigger_type?: 'scheduled' | 'manual';
  id: string;
  task_id: string;
  agent_id: string;
  group_id: string | null;
  conversation_id: string;
  status: string;
  instruction: string;
  output_preview: string | null;
  notify_channel_id: string | null;
  started_at: string;
  finished_at: string | null;
  error: string | null;
};

export type TaskWorkspaceView = Exclude<AssistantTaskView, 'today' | 'all'> | 'notes';

export type MemoGroup = { id: string; name: string; count: number };
export type MemoGroups = { groups: MemoGroup[]; ungrouped: number };

export type QuickNote = {
  group_id: string | null;
  id: string;
  title: string;
  content: string;
  created_at: string;
  updated_at: string;
  version: number;
};

export type AssistantTaskSummary = {
  quick_notes?: number;
  manual?: number;
  manual_with_runs?: number;
  manual_without_runs?: number;
  scheduled?: number;
  paused?: number;
  ended?: number;
  automatic: number;
  total: number;
  today: number;
  added_today: number;
};

export type CreateTaskPayload = {
  kind?: TaskKind;
  execution_conversation_id?: string | null;
  notify_channel_id?: string | null;
  source_conversation_id?: string;
  schedule?: TaskSchedule | null;
  title: string;
  notes?: string;
  executor_agent_id?: string | null;
  executor_group_id?: string | null;
  default_instruction?: string;
};

export type UpdateTaskPayload = {
  kind?: TaskKind;
  execution_conversation_id?: string | null;
  notify_channel_id?: string | null;
  schedule?: TaskSchedule | null;
  schedule_enabled?: boolean;
  title?: string;
  notes?: string;
  executor_agent_id?: string | null;
  executor_group_id?: string | null;
  default_instruction?: string;
};

export type RunTaskPayload = {
  conversation_id?: string;
  agent_id?: string;
  group_id?: string;
  instruction?: string;
};
