import { useState } from 'react';
import { Bot, ChevronDown, MessagesSquare } from 'lucide-react';
import { Button, FormField, SearchInput } from '../../components/ui';
import { useI18n } from '../../i18n';
import { ExecutorOptions } from '../../components/ExecutorOptions';
import { agentDisplayName } from '../../components/AgentListItem';
import { executorValue, parseTaskExecutor } from '../../utils/executor';
import type { Agent, ChatGroup, ChatChannel } from '../../types';
import { feishuChatLabel } from './channelTypes';

type FieldProps = {
  value: string;
  disabled: boolean;
  onChange: (id: string) => void;
};

export function BindingTargetField({ agents, groups, value, disabled, onCreateGroup, onChange }: FieldProps & {
  agents: Agent[];
  groups: ChatGroup[];
  onCreateGroup?: () => void;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const target = parseTaskExecutor(value);
  const search = agents.length + groups.length >= 6;
  const term = search ? query.trim().toLowerCase() : '';
  const matches = (name: string, id: string) => name.toLowerCase().includes(term) || id.toLowerCase().includes(term);
  const names = new Map<string, number>();
  for (const name of [...agents.map((agent) => agentDisplayName(agent, t)), ...groups.map((group) => group.name)]) {
    names.set(name, (names.get(name) ?? 0) + 1);
  }
  const label = (name: string, id: string) => (names.get(name) ?? 0) > 1 ? `${name} · ${id.slice(0, 8)}` : name;
  const visibleAgents = agents.filter((a) => a.id === value || matches(agentDisplayName(a, t), a.id));
  const visibleGroups = groups.filter((g) => executorValue(null, g.id) === value || matches(g.name, g.id));
  const noMatches = term && !visibleAgents.some((a) => matches(agentDisplayName(a, t), a.id))
    && !visibleGroups.some((g) => matches(g.name, g.id));
  return <FormField label={t('channels.target')} htmlFor="channel-target" required
    action={!groups.length && onCreateGroup && <Button variant="ghost" size="sm" disabled={disabled} onClick={onCreateGroup}>{t('group.create')}</Button>}
    hint={t(!target ? 'channels.targetHint' : target.kind === 'group' ? 'channels.groupHintLocal' : 'channels.agentHint')}>
    {search && <SearchInput preventSubmit placement="content" value={query} onChange={setQuery}
      placeholder={t('channels.searchTargets')} />}
    <select id="channel-target" value={value} required disabled={disabled} onChange={(e) => {
      onChange(e.target.value);
      setQuery('');
    }}>
      <option value="">{t('tasks.detail.executorPlaceholder')}</option>
      <ExecutorOptions agents={visibleAgents} groups={visibleGroups} value={value} optionLabel={label}
        agentLabel={t('channels.singleAgent')} filtering={Boolean(term)} />
    </select>
    {noMatches && <span role="status" className="channel-guide-note">{t('channels.noMatches')}</span>}
  </FormField>;
}

export function BindingSessionField({ choices, value, disabled, loading, hint, onChange }: FieldProps & {
  choices: Array<{ id: string; title: string }>;
  loading: boolean;
  hint: string;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const search = choices.length >= 6 && !loading;
  const term = search ? query.trim().toLowerCase() : '';
  const matches = new Set(choices.filter(({ title, id }) => title.toLowerCase().includes(term) || id.toLowerCase().includes(term)));
  const counts = new Map<string, number>();
  for (const { title } of choices) counts.set(title, (counts.get(title) ?? 0) + 1);
  const missing = value && value !== '__new__' && !loading && !choices.some((item) => item.id === value);
  return <FormField label={t('channels.session')} htmlFor="channel-session" required hint={hint}>
    {search && <SearchInput preventSubmit placement="content" value={query} onChange={setQuery}
      placeholder={t('channels.searchSessions')} />}
    <select id="channel-session" value={value} required disabled={disabled || loading} onChange={(e) => {
      onChange(e.target.value);
      setQuery('');
    }}>
      <option value="">{t(loading ? 'channels.loading' : 'channels.selectSession')}</option>
      {missing && <option value={value} disabled>{t('channels.deletedSession')}</option>}
      {choices.filter((item) => item.id === value || matches.has(item)).map(({ id, title }) => (
        <option key={id} value={id}>{(counts.get(title) ?? 0) > 1 ? `${title} · ${id.slice(0, 8)}` : title}</option>
      ))}
      <option value="__new__">{t('channels.newSession')}</option>
    </select>
    {term && !matches.size && <span role="status" className="channel-guide-note">{t('channels.noMatches')}</span>}
  </FormField>;
}

export function ChannelBinding({ channel }: { channel: ChatChannel }) {
  const { t } = useI18n();
  const sessionTitle = channel.conversation_title ?? t('channels.deletedSession');
  return <div className={`channel-binding${channel.binding_valid ? '' : ' is-invalid'}`}>
    <div className="channel-binding-target">
      {channel.agent_id ? <Bot size={14} aria-hidden="true" /> : <MessagesSquare size={14} aria-hidden="true" />}
      <span>{t(channel.agent_id ? 'channels.agent' : 'channels.group')}</span>
      <strong>{channel.agent_id ? channel.agent_name ?? t('tasks.unavailableAgent') : channel.group_name ?? t('channels.deletedGroup')}</strong>
    </div>
    <span className="channel-binding-arrow" aria-hidden="true">→</span>
    <div className="channel-binding-target">
      <span>{t('channels.sessionShort')}</span>
      <strong className="channel-session-title" title={sessionTitle}>{sessionTitle}</strong>
    </div>
  </div>;
}

export function FeishuRoutingSummary({ channel }: { channel: ChatChannel }) {
  const { t } = useI18n();
  const options = channel.feishu_options;
  if (channel.kind !== 'feishu' || !options) return null;
  const chats = options.group_mode === 'off' ? [] : options.allowed_chats;
  const target = options.notifications ? options.notification_target ?? 'owner' : 'off';
  const recipients = target === 'both' || target === 'groups' ? options.notification_chats : [];
  const notice = <span>{t('channels.access.target')} · {t(`channels.access.${target}`)}</span>;
  if (!chats.length) return <div className="channel-routing-summary">
    <span>{t('channels.privateOnly')}</span>{notice}
  </div>;
  return <details className="channel-routing-summary">
    <summary>
      <ChevronDown size={14} />
      <span>{t('channels.chatCount', { count: chats.length })}</span>
      {notice}
    </summary>
    <strong>{t(`channels.routing.${options.group_mode}`)}</strong>
    <ul>{chats.map((id) => (
      <li key={id}>
        <span>{feishuChatLabel(options, id)}</span>
        {recipients.includes(id) && <strong>{t('channels.receivesTasks')}</strong>}
      </li>
    ))}</ul>
  </details>;
}
