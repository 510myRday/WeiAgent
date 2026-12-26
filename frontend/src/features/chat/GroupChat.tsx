import { type ReactNode, useEffect, useId, useState } from 'react';
import { ArrowUpRight, ChevronDown, ChevronRight, CircleAlert, CircleCheck, Clock3, Eye, FileInput, FileOutput, Image as ImageIcon, LoaderCircle, Maximize2, MessageSquareText, Square, Users, Wrench, X } from 'lucide-react';
import type { Agent, ChatGroup, GroupDispatch, ImageAttachment, ToolCallState } from '../../types';
import { AvatarBadge } from '../../components/AvatarPicker';
import { agentDisplayDescription, agentDisplayName } from '../../components/AgentListItem';
import { Button, Dialog, FormField, useFeedback } from '../../components/ui';
import { saveGroup, readConversationMessages } from '../../api';
import { listTools, toUiMessageItems } from '../../hooks/conversationMessages';
import { ToolCallCard } from '../../components/ToolCallCard';
import { AttachmentImage } from './AttachmentImage';
import { useSessionState } from '../../hooks/useSessionState';
import { useNow } from '../../hooks/useNow';
import { pollWhileVisible } from '../../hooks/usePolling';
import { useViewActive } from '../../hooks/useViewActivity';
import { useI18n } from '../../i18n';

type GroupDraft = { name: string; coordinatorId?: string; members: string[] };

export function GroupEditor({ open, group, agents, onClose, onSaved, onDelete, onCreateAgent }: {
  open: boolean; group?: ChatGroup; agents: Agent[]; onClose: () => void;
  onSaved: (group: ChatGroup) => void; onDelete?: () => void; onCreateAgent?: () => void;
}) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const memberHeadingId = useId();
  const [busy, setBusy] = useState(false);
  const [drafts, setDrafts] = useSessionState<Record<string, GroupDraft>>('group-drafts', {});
  const groupKey = group?.id ?? 'new';
  const draft = drafts[groupKey];
  const name = draft?.name ?? group?.name ?? '';
  const savedCoordinatorId = draft?.coordinatorId ?? group?.coordinator_agent_id;
  const coordinatorId = agents.find((agent) => agent.id === savedCoordinatorId)?.id ?? '';
  const candidates = agents.filter((agent) => agent.id !== coordinatorId);
  // Exclude deleted agents and the current coordinator, including in older session drafts.
  const candidateIds = new Set(candidates.map((agent) => agent.id));
  const selectedIds = new Set((draft?.members ?? group?.member_ids ?? []).filter((id) => candidateIds.has(id)));
  const members = [...selectedIds];
  const canSave = name.trim() && coordinatorId && members.length > 0;

  function updateDraft(change: Partial<GroupDraft>) {
    setDrafts((current) => ({ ...current, [groupKey]: { name, coordinatorId, members, ...change } }));
  }

  async function submit() {
    if (!canSave || busy) return;
    setBusy(true);
    try {
      const saved = await saveGroup({ name: name.trim(), coordinator_agent_id: coordinatorId, member_ids: members }, group?.id);
      setDrafts((current) => {
        const next = { ...current };
        delete next[groupKey];
        return next;
      });
      onSaved(saved);
      onClose();
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('error.unknown'));
    } finally {
      setBusy(false);
    }
  }
  return (
    <Dialog open={open} busy={busy} closeOnBackdrop={false} onClose={busy ? undefined : onClose} title={t(group ? 'group.settings' : 'group.create')} description={t('group.createHint')} icon={<Users size={22} />} closeLabel={t('common.close')}
      footer={<><Button variant="ghost" onClick={onClose} disabled={busy}>{t('common.cancel')}</Button><Button variant="primary" onClick={() => void submit()} disabled={busy || !canSave}>{t(busy ? 'common.saving' : group ? 'common.save' : 'group.create')}</Button></>}>
      <div className="group-editor">
        <FormField label={t('group.name')} required>
          <input value={name} onChange={(e) => updateDraft({ name: e.target.value })} maxLength={80} autoComplete="off" disabled={busy} />
        </FormField>
        <FormField label={t('group.coordinator')} required>
          <select value={coordinatorId} disabled={busy} onChange={(e) => {
            const id = e.target.value;
            updateDraft({ coordinatorId: id, members: members.filter((member) => member !== id) });
          }}>
            <option value="" disabled>{t('group.chooseCoordinator')}</option>
            {agents.map((agent) => <option key={agent.id} value={agent.id}>{agentDisplayName(agent, t)}</option>)}
          </select>
        </FormField>
        <div className="group-member-heading" id={memberHeadingId}>{t('group.subagents', { count: members.length })}</div>
        {agents.length < 2 ? (
          <div className="inline-status">
            <p>{t('group.noMembers')}</p>
            {onCreateAgent ? <Button onClick={onCreateAgent}>{t('agentConfig.create')}</Button> : null}
          </div>
        ) : (
          <div className="group-member-options" role="group" aria-labelledby={memberHeadingId}>
            {candidates.map((agent) => {
              const checked = selectedIds.has(agent.id);
              return (
                <label className="group-member-option" key={agent.id}>
                  <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} />
                  <span><strong>{agentDisplayName(agent, t)}</strong><small>{agentDisplayDescription(agent, t)}</small></span>
                  <input type="checkbox" checked={checked} disabled={busy}
                    onChange={() => updateDraft({ members: checked ? members.filter((id) => id !== agent.id) : [...members, agent.id] })} />
                </label>
              );
            })}
          </div>
        )}
        {onDelete ? <Button variant="danger" onClick={onDelete} disabled={busy}>{t('group.delete')}</Button> : null}
      </div>
    </Dialog>
  );
}

export function GroupAvatar({ group, agents = [], count }: {
  group?: ChatGroup; agents?: Agent[]; count?: number;
}) {
  const memberIds = group
    ? [...new Set([group.coordinator_agent_id, ...group.member_ids])]
    : [];
  const members = memberIds
    .map((id) => agents.find((agent) => agent.id === id))
    .filter((agent): agent is Agent => Boolean(agent));
  const total = count ?? memberIds.length;
  const visibleMembers = members.slice(0, 4);

  if (visibleMembers.length === 0) {
    return <span className="chat-avatar avatar-muted" aria-hidden="true"><Users size={23} /></span>;
  }

  return <span className="group-avatar has-mosaic" aria-hidden="true">
    <span className="group-avatar-mosaic">
      {visibleMembers.map((agent) => (
        <AvatarBadge
          key={agent.id}
          icon={agent.avatar_icon}
          color={agent.avatar_color}
          className="row-avatar group-avatar-tile"
        />
      ))}
    </span>
    <small>{total}</small>
  </span>;
}

export function GroupTaskCard({ task, agents, position, onInspect, onCancel }: {
  task: GroupDispatch; agents: Agent[]; position?: number;
  onInspect: (task: GroupDispatch) => void; onCancel: (task: GroupDispatch) => void;
}) {
  const { t } = useI18n();
  const agent = agents.find((a) => a.id === task.agent_id);
  const active = !['done', 'cancelled'].includes(task.status);
  const now = useNow(active);
  const label = task.coordinator_error ? 'coordinator_failed' : task.status === 'done' ? task.outcome ?? 'completed' : task.status;
  const seconds = Math.max(0, Math.floor(((active ? now : Date.parse(task.updated_at)) - Date.parse(task.created_at)) / 1000));
  return <div className={`group-task-card is-${task.status}`}>
    <div className="group-task-identity">
      {agent ? <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} /> : <Users size={20} />}
      <div className="group-task-content">
        <div className="group-task-heading">
          <strong>{agent ? agentDisplayName(agent, t) : t('group.removedMember')}</strong>
          <span className="group-task-status">
            {task.status === 'running' || task.status === 'processing' ? <LoaderCircle size={13} className="is-spinning" /> : task.status === 'done' && task.outcome === 'completed' ? <CircleCheck size={13} /> : <Clock3 size={13} />}
            <span>{t(`group.status.${label}`)}{position ? ` · ${t('group.queuePosition', { count: position })}` : ''}</span>
            {Number.isFinite(seconds) ? <small>{t('group.elapsed', { count: seconds })}</small> : null}
            {task.attachments?.length ? <span className="group-task-image-badge" title={t('group.referenceImages', { count: task.attachments.length })}><ImageIcon size={12} aria-hidden="true" />{task.attachments.length}</span> : null}
            {active && task.phase === 'waiting_for_approval' ? <strong>{t('group.approvalRequired')}</strong> : null}
          </span>
          <span className="group-task-actions">
            <button className="group-task-inspect" type="button" onClick={() => onInspect(task)}><Eye size={12} aria-hidden="true" /><span>{t('group.inspect')}</span></button>
            {active ? <button className="group-task-cancel" type="button" onClick={() => onCancel(task)} aria-label={t('group.cancelTask')}><X size={13} /></button> : null}
          </span>
        </div>
        <small className="group-task-prompt">{task.prompt}</small>
      </div>
    </div>
  </div>;
}

export function GroupCollaborationPanel({ tasks, agents, onInspect, onCancel, onStop }: {
  tasks: GroupDispatch[]; agents: Agent[]; onInspect: (task: GroupDispatch) => void;
  onCancel: (task: GroupDispatch) => void; onStop: () => void;
}) {
  const { t } = useI18n();
  const [expanded, setExpanded] = useState(true);
  const active = tasks.filter((task) => !['done', 'cancelled'].includes(task.status));
  // Completed tasks stay in the conversation timeline; this tray is only for live work.
  if (!active.length) return null;
  const queue = active.filter((task) => task.status === 'replied').sort((a, b) => Date.parse(a.reported_at ?? a.updated_at) - Date.parse(b.reported_at ?? b.updated_at));
  const queuePosition = new Map(queue.map((task, index) => [task.id, index + 1]));
  return <section className="group-collaboration" aria-label={t('group.collaboration')}>
    <div className="group-collaboration-header">
      <button type="button" className="group-collaboration-toggle" onClick={() => setExpanded((value) => !value)} aria-expanded={expanded}>
        {expanded ? <ChevronDown size={14} aria-hidden="true" /> : <ChevronRight size={14} aria-hidden="true" />}
        <Users size={14} aria-hidden="true" />
        <strong>{t('group.collaboration')}</strong>
        <span className="group-collaboration-count">{t('group.activeCount', { count: active.length })}</span>
      </button>
      <button type="button" className="group-collaboration-stop" onClick={onStop} title={t('group.stop')}><Square size={11} aria-hidden="true" />{t('group.stop')}</button>
    </div>
    {expanded ? <ul className="group-task-list">
      {active.map((task) => <GroupTaskRow key={task.id} task={task} agents={agents} position={queuePosition.get(task.id)} onInspect={onInspect} onCancel={onCancel} />)}
    </ul> : null}
  </section>;
}

function GroupTaskRow({ task, agents, position, onInspect, onCancel }: {
  task: GroupDispatch; agents: Agent[]; position?: number;
  onInspect: (task: GroupDispatch) => void; onCancel: (task: GroupDispatch) => void;
}) {
  const { t } = useI18n();
  const agent = agents.find((item) => item.id === task.agent_id);
  const label = task.coordinator_error ? 'coordinator_failed' : task.status;
  const now = useNow();
  const seconds = Math.max(0, Math.floor((now - Date.parse(task.created_at)) / 1000));
  return <li className={`group-task-row is-${task.status}`}>
    {agent ? <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} /> : <span className="group-task-row-fallback" aria-hidden="true"><Users size={14} /></span>}
    <div className="group-task-row-body">
      <div className="group-task-row-line">
        <strong>{agent ? agentDisplayName(agent, t) : t('group.removedMember')}</strong>
        <span className="group-task-row-status">
          {task.status === 'running' || task.status === 'processing' ? <LoaderCircle size={12} className="is-spinning" aria-hidden="true" /> : <Clock3 size={12} aria-hidden="true" />}
          <span title={`${t(`group.status.${label}`)}${position ? ` · ${t('group.queuePosition', { count: position })}` : ''}`}>{t(`group.status.${label}`)}{position ? ` · ${t('group.queuePosition', { count: position })}` : ''}</span>
          {Number.isFinite(seconds) ? <small>{t('group.elapsed', { count: seconds })}</small> : null}
          {task.attachments?.length ? <span className="group-task-image-badge" title={t('group.referenceImages', { count: task.attachments.length })}><ImageIcon size={11} aria-hidden="true" />{task.attachments.length}</span> : null}
          {task.phase === 'waiting_for_approval' ? <em>{t('group.approvalRequired')}</em> : null}
        </span>
        <span className="group-task-row-actions">
          <button className="group-task-inspect" type="button" onClick={() => onInspect(task)}><Eye size={11} aria-hidden="true" /><span>{t('group.inspect')}</span></button>
          <button className="group-task-cancel" type="button" onClick={() => onCancel(task)} aria-label={t('group.cancelTask')}><X size={12} aria-hidden="true" /></button>
        </span>
      </div>
      <small className="group-task-row-prompt" title={task.prompt}>{task.prompt}</small>
    </div>
  </li>;
}

export function GroupTaskDetail({ task, agents, onRetry }: {
  task: GroupDispatch; agents: Agent[]; onRetry?: (task: GroupDispatch) => void;
}) {
  const { t } = useI18n();
  const childSnapshot = useGroupChildConversation(task);
  const agent = agents.find((item) => item.id === task.agent_id);
  const active = !['done', 'cancelled'].includes(task.status);
  const now = useNow(active);
  const label = task.coordinator_error ? 'coordinator_failed' : task.status === 'done' ? task.outcome ?? 'completed' : task.status;
  const seconds = Math.max(0, Math.floor(((active ? now : Date.parse(task.updated_at)) - Date.parse(task.created_at)) / 1000));
  const isFailed = Boolean(task.coordinator_error) || task.outcome === 'failed';
  const isWarning = task.outcome === 'blocked';
  const isFinished = task.status === 'done' && task.outcome === 'completed';
  const isCancelled = task.status === 'cancelled' || task.outcome === 'cancelled';
  const tone = isFailed ? 'danger' : isWarning ? 'warning' : isFinished ? 'success' : isCancelled ? 'neutral' : 'active';
  const statusIcon = isFailed || isWarning
    ? <CircleAlert size={13} aria-hidden="true" />
    : isFinished
      ? <CircleCheck size={13} aria-hidden="true" />
      : isCancelled
        ? <X size={13} aria-hidden="true" />
        : task.status === 'running' || task.status === 'processing'
          ? <LoaderCircle size={13} className="is-spinning" aria-hidden="true" />
          : <Clock3 size={13} aria-hidden="true" />;

  const referenceCount = task.attachments?.length ?? 0;
  const resultCount = childSnapshot.resultImages.length;
  const toolCount = childSnapshot.tools.length;

  return <div className={`group-task-detail is-${task.status}`}>
    <section className="group-task-detail-summary">
      {agent ? <AvatarBadge icon={agent.avatar_icon} color={agent.avatar_color} /> : <span className="group-task-detail-avatar" aria-hidden="true"><Users size={18} /></span>}
      <div className="group-task-detail-summary-copy">
        <div className="group-task-detail-summary-heading">
          <strong>{agent ? agentDisplayName(agent, t) : t('group.removedMember')}</strong>
          <span className={`group-task-detail-status is-${tone}`}>{statusIcon}<span>{t(`group.status.${label}`)}</span></span>
        </div>
        <div className="group-task-detail-summary-meta">
          {Number.isFinite(seconds) ? <span><Clock3 size={12} aria-hidden="true" />{t('group.elapsed', { count: seconds })}</span> : null}
          {active && task.phase === 'waiting_for_approval' ? <span className="is-warning">{t('group.approvalRequired')}</span> : null}
        </div>
      </div>
    </section>

    <div className="group-task-detail-groups">
      <GroupTaskDetailGroup
        tone="input"
        icon={<FileInput size={17} aria-hidden="true" />}
        title={t('group.inputSection')}
        description={t('group.inputHint')}
        meta={referenceCount ? t('group.referenceImages', { count: referenceCount }) : undefined}
      >
        <div className="group-task-detail-field">
          <div className="group-task-detail-field-heading">
            <h4><MessageSquareText size={13} aria-hidden="true" />{t('group.taskPrompt')}</h4>
          </div>
          <p className="group-task-detail-copy">{task.prompt}</p>
        </div>
        <GroupTaskAttachments attachments={task.attachments} embedded />
      </GroupTaskDetailGroup>

      <GroupTaskDetailGroup
        tone="output"
        icon={<FileOutput size={17} aria-hidden="true" />}
        title={t('group.outputSection')}
        description={t('group.outputHint')}
        meta={resultCount ? t('group.resultImages', { count: resultCount }) : undefined}
      >
        <GroupTaskResult task={task} resultImages={childSnapshot.resultImages} loading={childSnapshot.loading} />
      </GroupTaskDetailGroup>

      <GroupTaskDetailGroup
        tone="tools"
        icon={<Wrench size={17} aria-hidden="true" />}
        title={t('group.toolsSection')}
        description={t('group.toolsHint')}
        meta={t('group.toolCallCount', { count: toolCount })}
      >
        <GroupExecutionPreview key={task.id} task={task} tools={childSnapshot.tools} error={childSnapshot.error} embedded />
      </GroupTaskDetailGroup>
    </div>

    {task.coordinator_error ? <div className="group-task-detail-alert" role="alert">
      <CircleAlert size={17} aria-hidden="true" />
      <div><strong>{t('group.status.coordinator_failed')}</strong><p>{task.coordinator_error}</p></div>
      {onRetry ? <Button size="sm" variant="secondary" onClick={() => onRetry(task)}>{t('group.retryCoordinator')}</Button> : null}
    </div> : null}
  </div>;
}

function GroupTaskDetailGroup({ tone, icon, title, description, meta, children }: {
  tone: 'input' | 'output' | 'tools'; icon: ReactNode; title: string; description: string; meta?: string; children: ReactNode;
}) {
  return <section className={`group-task-detail-group is-${tone}`}>
    <header className="group-task-detail-group-header">
      <span className="group-task-detail-group-icon" aria-hidden="true">{icon}</span>
      <div className="group-task-detail-group-copy">
        <div className="group-task-detail-group-title">
          <h3>{title}</h3>
          {meta ? <span className="group-task-detail-group-meta">{meta}</span> : null}
        </div>
        <p>{description}</p>
      </div>
    </header>
    <div className="group-task-detail-group-body">{children}</div>
  </section>;
}

type GroupChildConversationSnapshot = {
  tools: ToolCallState[];
  resultImages: ImageAttachment[];
  error: string;
  loading: boolean;
};

function useGroupChildConversation(task: GroupDispatch): GroupChildConversationSnapshot {
  const { t } = useI18n();
  const viewActive = useViewActive();
  const [snapshot, setSnapshot] = useState<GroupChildConversationSnapshot>({
    tools: [],
    resultImages: [],
    error: '',
    loading: true,
  });

  useEffect(() => {
    if (!viewActive) return;
    let disposed = false;
    let fetching = false;
    async function refresh() {
      if (fetching) return;
      fetching = true;
      try {
        const page = await readConversationMessages(task.child_conversation_id);
        if (disposed) return;
        const start = task.child_user_message_id
          ? page.messages.findIndex((message) => message.id === task.child_user_message_id)
          : 0;
        const messages = page.messages.slice(start >= 0 ? start : 0);
        const seenImages = new Set<string>();
        const resultImages = messages
          .filter((message) => message.role === 'assistant')
          .flatMap((message) => message.attachments ?? [])
          .filter((attachment) => {
            if (seenImages.has(attachment.id)) return false;
            seenImages.add(attachment.id);
            return true;
          });
        const tools = toUiMessageItems(messages).flatMap(listTools).slice(-6);
        setSnapshot((current) => {
          const next = { tools, resultImages, error: '', loading: false };
          return JSON.stringify(current) === JSON.stringify(next) ? current : next;
        });
      } catch (cause) {
        if (!disposed) {
          setSnapshot((current) => ({
            ...current,
            error: cause instanceof Error ? cause.message : t('error.unknown'),
            loading: false,
          }));
        }
      } finally {
        fetching = false;
      }
    }
    const stop = ['queued', 'running'].includes(task.status) ? pollWhileVisible(refresh, 1000) : undefined;
    if (!stop) void refresh();
    return () => {
      disposed = true;
      stop?.();
    };
  }, [task.child_conversation_id, task.child_user_message_id, task.status, t, viewActive]);

  return snapshot;
}

export function GroupTaskResult({ task, resultImages, loading = false }: {
  task: GroupDispatch; resultImages?: ImageAttachment[]; loading?: boolean;
}) {
  const { t } = useI18n();
  const [preview, setPreview] = useState<ImageAttachment | null>(null);
  const images = resultImages ?? [];
  const report = task.report?.trim() ?? '';
  const active = !['done', 'cancelled'].includes(task.status);
  const fallback = loading
    ? t('group.loadingResult')
    : active
      ? t('group.waitingResults')
      : t('group.noTextReply');
  const reply = report || fallback;
  // The executor emits this exact sentinel for image-only runs. Keep the reply
  // surface visible, but treat the sentinel as an empty-state rather than prose.
  const isPlaceholder = !report || report === 'Task finished without a text reply';

  return <div className="group-task-result">
    <div className="group-task-detail-field">
      <div className="group-task-detail-field-heading">
        <h4><MessageSquareText size={13} aria-hidden="true" />{t('group.textReply')}</h4>
        {loading ? <LoaderCircle size={12} className="is-spinning group-task-detail-field-spinner" aria-hidden="true" /> : null}
      </div>
      <p className={`group-task-detail-copy${isPlaceholder ? ' is-placeholder' : ''}`}>{reply}</p>
    </div>

    {images.length ? <div className="group-task-detail-field group-task-result-images">
      <div className="group-task-detail-field-heading">
        <h4><ImageIcon size={13} aria-hidden="true" />{t('group.resultImageList')}</h4>
      </div>
      <div className="group-task-result-grid">{images.map((image) => (
        <button
          className="group-task-result-image"
          type="button"
          key={image.id}
          onClick={() => setPreview(image)}
          aria-label={`${t('chat.imagePreview')}: ${image.name}`}
        >
          <span className="group-task-result-image-frame"><AttachmentImage attachment={image} alt={image.name} loading="lazy" /></span>
          <span className="group-task-result-image-meta">
            <ImageIcon size={13} aria-hidden="true" />
            <span title={image.name}>{image.name}</span>
            <Maximize2 size={13} aria-hidden="true" />
          </span>
        </button>
      ))}</div>
    </div> : null}

    <Dialog
      open={Boolean(preview)}
      title={preview?.name ?? t('chat.imagePreview')}
      onClose={() => setPreview(null)}
      closeLabel={t('common.close')}
      size="lg"
      className="group-task-image-preview-dialog"
      backdrop="plain"
    >
      {preview ? <div className="group-task-image-preview"><AttachmentImage attachment={preview} alt={preview.name} /></div> : null}
    </Dialog>
  </div>;
}

export function GroupTaskDialog({ open, task, agents, onClose, onOpenHistory, onRetry }: {
  open: boolean; task?: GroupDispatch | null; agents: Agent[]; onClose: () => void;
  onOpenHistory: (task: GroupDispatch) => void; onRetry?: (task: GroupDispatch) => void;
}) {
  const { t } = useI18n();
  return <Dialog
    open={open && Boolean(task)}
    title={t('group.taskDetail')}
    onClose={onClose}
    closeLabel={t('common.close')}
    className="group-task-dialog"
    bodyClassName="group-task-dialog-body"
    headerActions={task ? <Button size="sm" className="group-task-history-action" variant="secondary" icon={<ArrowUpRight size={14} aria-hidden="true" />} aria-label={t('group.openHistory')} title={t('group.openHistory')} onClick={() => onOpenHistory(task)}>{t('group.openHistory')}</Button> : undefined}
  >
    {task ? <GroupTaskDetail key={task.id} task={task} agents={agents} onRetry={onRetry} /> : null}
  </Dialog>;
}


export function GroupTaskAttachments({ attachments, embedded = false }: { attachments?: ImageAttachment[]; embedded?: boolean }) {
  const { t } = useI18n();
  if (!attachments?.length) return null;
  const grid = <div className="group-task-attachment-grid">
    {attachments.map((attachment) => (
      <figure className="group-task-attachment" key={attachment.id}>
        <AttachmentImage attachment={attachment} alt={attachment.name} loading="lazy" />
        <figcaption title={attachment.name}>{attachment.name}</figcaption>
      </figure>
    ))}
  </div>;
  if (embedded) return <div className="group-task-detail-field group-task-attachments">
    <div className="group-task-detail-field-heading">
      <h4><ImageIcon size={13} aria-hidden="true" />{t('group.referenceImageList')}</h4>
    </div>
    {grid}
  </div>;
  return <section className="group-task-detail-section group-task-attachments">
    <h3>{t('group.referenceImages', { count: attachments.length })}</h3>
    <div className="group-task-detail-section-body">{grid}</div>
  </section>;
}

export function GroupExecutionPreview({ task, tools: providedTools, error: providedError, embedded = false }: {
  task: GroupDispatch; tools?: ToolCallState[]; error?: string; embedded?: boolean;
}) {
  const { t } = useI18n();
  const [loadedTools, setLoadedTools] = useState<ToolCallState[]>([]);
  const [loadedError, setLoadedError] = useState('');
  const shouldLoad = providedTools === undefined;
  const viewActive = useViewActive();
  useEffect(() => {
    if (!shouldLoad || !viewActive) return;
    let disposed = false;
    let fetching = false;
    async function refresh() {
      if (fetching) return;
      fetching = true;
      try {
        const page = await readConversationMessages(task.child_conversation_id);
        if (!disposed) {
          const nextTools = toUiMessageItems(page.messages).flatMap(listTools).slice(-6);
          setLoadedTools((current) => JSON.stringify(current) === JSON.stringify(nextTools) ? current : nextTools);
          setLoadedError('');
        }
      } catch (cause) { if (!disposed) setLoadedError(cause instanceof Error ? cause.message : t('error.unknown')); }
      finally { fetching = false; }
    }
    const stop = ['queued', 'running'].includes(task.status) ? pollWhileVisible(refresh, 1000) : undefined;
    if (!stop) void refresh();
    return () => { disposed = true; stop?.(); };
  }, [shouldLoad, task.child_conversation_id, task.status, t, viewActive]);
  const tools = providedTools ?? loadedTools;
  const error = providedError ?? loadedError;
  const content = <>
    {error ? <p className="group-task-detail-inline-error" role="alert">{error}</p> : null}
    {tools.length ? <div className="group-execution-list">{tools.map((tool) => {
        const statusLabel = t(tool.status === 'pending_approval' ? 'group.approvalRequired' : tool.status === 'completed' ? 'toolCard.completedGeneric' : tool.status === 'running' ? 'toolCard.executingGeneric' : tool.status === 'error' ? 'toolCard.executionError' : `toolCard.${tool.status}`);
        const statusTone = tool.status === 'completed' ? 'success' : tool.status === 'error' ? 'danger' : tool.status === 'pending_approval' ? 'warning' : 'active';
        return <details className="group-execution-item" key={tool.call_id}>
          <summary>
            <span className="group-execution-item-name"><ChevronRight size={13} aria-hidden="true" /><code>{tool.name}</code></span>
            <span className={`group-execution-item-status is-${statusTone}`}>{statusLabel}</span>
          </summary>
          <div className="group-execution-item-body"><ToolCallCard agentId={task.agent_id} toolName={tool.name} arguments={tool.arguments} status={tool.status} result={tool.result} /></div>
        </details>;
      })}</div> : <p className="group-task-detail-empty"><Wrench size={14} aria-hidden="true" /><span>{t('group.noToolActivity')}</span></p>}
  </>;
  if (embedded) return <div className="group-task-detail-field group-execution-preview">
    {content}
  </div>;
  return <section className="group-task-detail-section group-execution-preview">
    <h3>{t('group.recentTools')}<span className="group-task-detail-section-count">{tools.length}</span></h3>
    <div className="group-task-detail-section-body">{content}</div>
  </section>;
}
