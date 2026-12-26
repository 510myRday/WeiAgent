import { useState } from 'react';
import { ChevronDown, Plus, Trash2 } from 'lucide-react';
import { Button, FormField, IconButton, SearchInput } from '../../components/ui';
import { useI18n } from '../../i18n';
import { feishuChatLabel } from './channelTypes';
import type { FeishuMember, FeishuOptions } from '../../types';

type Props = {
  options: FeishuOptions;
  chats: string[];
  disabled: boolean;
  onChange: (next: FeishuOptions) => void;
};

export function FeishuChatLabels({ options, chats, disabled, onChange }: Props) {
  const { t } = useI18n();
  return <details className="channel-guide feishu-labels">
    <summary>{t('channels.chatLabels', { count: chats.length })}<ChevronDown size={16} /></summary>
    <p className="channel-guide-note">{t('channels.chatLabelHint')}</p>
    {chats.slice(0, 50).map((id) => (
      <label key={id}>
        <code>{id}</code>
        <input value={options.chat_labels?.[id] ?? ''} disabled={disabled} maxLength={40}
          aria-label={t('channels.chatLabel', { id })} placeholder={t('channels.labelPlaceholder')}
          onChange={(event) => onChange({ ...options, chat_labels: { ...options.chat_labels, [id]: event.target.value } })} />
      </label>
    ))}
  </details>;
}

function ChatChecks({ options, chats, selected, onChange }: {
  options: FeishuOptions;
  chats: string[];
  selected: string[];
  onChange: (next: string[]) => void;
}) {
  const { t } = useI18n();
  const [query, setQuery] = useState('');
  const search = chats.length >= 6;
  const term = search ? query.trim().toLowerCase() : '';
  const visible = [...new Set([...chats, ...selected])].filter((id) =>
    !chats.includes(id) || feishuChatLabel(options, id).toLowerCase().includes(term));
  return <>
    {search && <div>
      <SearchInput preventSubmit placement="content" value={query} onChange={setQuery} placeholder={t('channels.searchChats')} />
      <p role="status">{t('channels.selectedChats', { count: selected.length })}</p>
    </div>}
    {!visible.length && term && <p>{t('channels.noMatches')}</p>}
    {visible.map((id) => (
      <label key={id}>
        <input type="checkbox" checked={selected.includes(id)}
          onChange={(e) => onChange(e.target.checked ? [...selected, id] : selected.filter((v) => v !== id))} />
        <span>{feishuChatLabel(options, id)}{!chats.includes(id) && <strong className="channel-inline-error"> · {t('channels.access.removed')}</strong>}</span>
      </label>
    ))}
  </>;
}

export function FeishuAccess({ options, chats, disabled, onChange }: Props) {
  const { t } = useI18n();
  const { members, notification_target: target } = options;
  function update(index: number, patch: Partial<FeishuMember>) {
    onChange({ ...options, members: members.map((m, i) => i === index ? { ...m, ...patch } : m) });
  }
  return <>
    <details className="channel-guide feishu-access">
      <summary>{t('channels.access.members', { count: members.length })}<ChevronDown size={16} /></summary>
      <p>{t('channels.access.identity')}</p>
      {members.map((member, i) => (
        <fieldset key={i} disabled={disabled}>
          <legend>{t('channels.access.member', { count: i + 1 })}</legend>
          <div className="feishu-member-row">
            <input aria-label={t('channels.access.openId', { count: i + 1 })} placeholder="Open ID · ou_…"
              autoComplete="off" value={member.open_id} onChange={(e) => update(i, { open_id: e.target.value.trim() })} />
            <select aria-label={t('channels.access.role', { count: i + 1 })} value={member.execute ? 'execute' : 'chat'}
              onChange={(e) => update(i, { execute: e.target.value === 'execute' })}>
              <option value="chat">{t('channels.access.chat')}</option>
              <option value="execute">{t('channels.access.execute')}</option>
            </select>
            <IconButton size="sm" variant="ghost" label={t('channels.access.remove', { count: i + 1 })}
              onClick={() => onChange({ ...options, members: members.filter((_, n) => n !== i) })}>
              <Trash2 size={15} />
            </IconButton>
          </div>
          <p className={member.execute ? 'feishu-access-warning' : undefined}>{t(member.execute ? 'channels.access.executeHint' : 'channels.access.chatHint')}</p>
          <label><input type="checkbox" checked={member.private} onChange={(e) => update(i, { private: e.target.checked })} />
            {t('channels.access.private')}</label>
          <ChatChecks options={options} chats={chats} selected={member.chats} onChange={(next) => update(i, { chats: next })} />
        </fieldset>
      ))}
      <Button size="sm" disabled={disabled || members.length >= 100} icon={<Plus size={14} />}
        onClick={() => onChange({ ...options, members: [...members, { open_id: '', private: false, execute: false, chats: [] }] })}>
        {t('channels.access.add')}
      </Button>
    </details>
    <div className="feishu-access">
      <FormField label={t('channels.access.target')} htmlFor="fs-target" hint={t('channels.access.targetHint')}>
        <select id="fs-target" value={options.notifications ? target : 'off'} disabled={disabled}
          onChange={(e) => {
            const next = e.target.value as FeishuOptions['notification_target'] | 'off';
            onChange({ ...options, notifications: next !== 'off', notification_target: next === 'off' ? 'owner' : next,
              notification_chats: next === 'groups' || next === 'both' ? options.notification_chats : [] });
          }}>
          {(['off', 'owner', 'groups', 'both'] as const).map((key) => (
            <option key={key} value={key}>{t(`channels.access.${key}`)}</option>
          ))}
        </select>
      </FormField>
      {options.notifications && target !== 'owner' && (
        <fieldset disabled={disabled}>
          <legend>{t('channels.access.recipients')}</legend>
          <p className="feishu-access-warning">{t(chats.length ? 'channels.access.public' : 'channels.access.needChats')}</p>
          <ChatChecks options={options} chats={chats} selected={options.notification_chats} onChange={(next) => onChange({ ...options, notification_chats: next })} />
        </fieldset>
      )}
    </div>
  </>;
}
