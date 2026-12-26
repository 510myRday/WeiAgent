import { useEffect, useState, type FormEvent } from 'react';
import { ChevronDown, Copy, ExternalLink, LoaderCircle } from 'lucide-react';
import { connectFeishu, pairFeishu } from '../../api';
import { Button, Dialog, FormField, IconButton, useFeedback } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { ChatChannel, FeishuOptions } from '../../types';
import { userErrorMessage } from '../../utils/userError';
import { feishuNotificationTarget } from './channelTypes';
import { ChannelBinding } from './ChannelBinding';
import { FeishuAccess, FeishuChatLabels } from './FeishuAccess';

const defaults: FeishuOptions = {
  members: [], notification_target: 'owner', notification_chats: [],
  cards: true, progress: true, approvals: true, sessions: true, shortcuts: true,
  notifications: true, group_mode: 'off', allowed_chats: [],
};

type Props = {
  channel: ChatChannel;
  onClose: () => void;
  onSaved: (channel: ChatChannel) => void;
};

type GuideProps = {
  editing: boolean;
  groupsEnabled: boolean;
  copy: (value: string) => Promise<void>;
};

function FeishuSetupGuide({ editing, groupsEnabled, copy }: GuideProps) {
  const { t } = useI18n();
  const scopes = [
    { key: 'receivePrivate', id: 'im:message.p2p_msg:readonly', type: 'required' },
    { key: 'sendBot', id: 'im:message:send_as_bot', type: 'required' },
    { key: 'mentions', id: 'im:message.group_at_msg:readonly', type: groupsEnabled ? 'required' : 'conditional' },
    { key: 'includeBot', id: 'im:message.group_at_msg.include_bot:readonly', type: 'alternative' },
    { key: 'download', id: 'im:message:readonly', type: 'conditional', alternative: 'im:message.history:readonly' },
    { key: 'upload', id: 'im:resource:upload', type: 'conditional', alternative: 'im:resource' },
    { key: 'chatInfo', id: 'im:chat:read', type: 'optional' },
  ] as const;
  const requiredCount = scopes.filter((scope) => scope.type === 'required').length;
  const copyButton = (id: string) => (
    <IconButton size="sm" variant="ghost" label={`${t('chat.copy')} ${id}`} onClick={() => void copy(id)}>
      <Copy size={14} />
    </IconButton>
  );
  const subscription = (key: 'events' | 'callbacks', id: string, label: string, hint: string) => (
    <details className="feishu-step">
      <summary>
        <span className="feishu-step-copy">
          <strong>{t(`channels.setup.${key}`)}</strong>
          <span>{hint}</span>
        </span>
        <span className={key === 'events' ? 'feishu-required' : 'feishu-optional'}>
          {t(key === 'events' ? 'channels.setup.required' : 'channels.setup.optional')}
        </span>
        <ChevronDown size={16} />
      </summary>
      <div className="feishu-entry">
        <span>{label}</span><code>{id}</code>{copyButton(id)}
      </div>
    </details>
  );

  return <div className="feishu-guide">
    <details className="feishu-step">
      <summary>
        <span className="feishu-step-copy">
          <strong>{t('channels.setup.permissions')}</strong>
          <span>{t('channels.setup.grant')}</span>
        </span>
        <span className="feishu-required">{t('channels.setup.requiredCount', { count: requiredCount })}</span>
        <ChevronDown size={16} />
      </summary>
      <ul>
        {scopes.map((scope) => (
          <li key={scope.id}>
            <details className="feishu-scope">
              <summary>
                <ChevronDown size={14} />
                <span className={scope.type === 'required' ? 'feishu-required' : 'feishu-optional'}>
                  {t(`channels.setup.${scope.type}`)}
                </span>
                {t(`channels.setup.${scope.key}`)}
              </summary>
              <div className="feishu-scope-detail">
                <code>{scope.id}</code>
                <p>{t(`channels.setup.${scope.key}Hint`)}</p>
                {'alternative' in scope && <div className="feishu-entry">
                  <span>{t('channels.setup.alternative')}</span>
                  <code>{scope.alternative}</code>{copyButton(scope.alternative)}
                </div>}
              </div>
            </details>
            {copyButton(scope.id)}
          </li>
        ))}
      </ul>
    </details>
    {!editing && <>
      {subscription('events', 'im.message.receive_v1', t('channels.setup.receive'), t('channels.setup.subscribe'))}
      {subscription('callbacks', 'card.action.trigger', t('channels.setup.card'), t('channels.setup.interactions'))}
      <section className="feishu-step-copy">
        <h3>{t('channels.setup.release')}</h3>
        <p>{t('channels.setup.publish')}</p>
      </section>
    </>}
  </div>;
}

export function FeishuDialog({ channel, onClose, onSaved }: Props) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [editing, setEditing] = useState(!channel.configured);
  const [appId, setAppId] = useState(channel.feishu_app_id ?? '');
  const [secret, setSecret] = useState('');
  const [options, setOptions] = useState<FeishuOptions>({ ...defaults, ...channel.feishu_options });
  const [chats, setChats] = useState(options.allowed_chats.join(', '));
  const [pair, setPair] = useState<{ code: string; expires_at: number }>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => {
    if (!pair) return;
    const timer = setTimeout(() => setPair(undefined), Math.max(0, pair.expires_at * 1000 - Date.now()));
    return () => clearTimeout(timer);
  }, [pair]);

  const allowed = options.group_mode === 'off' ? [] : [...new Set(chats.split(/[,，\s]+/).filter(Boolean))];
  const validChats = allowed.filter((id) => /^oc_[a-zA-Z0-9_-]+$/.test(id) && id.length <= 160);

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (busy) return;
    setError(''); setBusy(true);
    try {
      if (options.group_mode !== 'off' && (!allowed.length || allowed.length > 50 || allowed.length !== validChats.length
        || (options.group_mode === 'fixed' && allowed.length !== 1))) {
        setError(t('channels.access.invalidChats'));
        return;
      }
      const users = new Set<string>();
      for (const [i, member] of options.members.entries()) {
        if (!/^ou_[a-zA-Z0-9_-]+$/.test(member.open_id) || member.open_id.length > 160 || users.has(member.open_id)
          || (!member.private && !member.chats.length) || member.chats.some((chat) => !allowed.includes(chat))) {
          setError(t('channels.access.invalidMember', { count: i + 1 }));
          return;
        }
        users.add(member.open_id);
      }
      if (options.notifications && options.notification_target !== 'owner'
        && (!options.notification_chats.length || options.notification_chats.some((id) => !allowed.includes(id)))) {
        setError(t('channels.access.invalidTarget'));
        return;
      }
      const labels = Object.fromEntries(allowed.flatMap((id) => {
        const label = options.chat_labels?.[id]?.trim();
        return label ? [[id, label]] : [];
      }));
      const next = { ...options, allowed_chats: allowed, chat_labels: labels };
      const saved = await connectFeishu(channel.id, appId.trim(), secret.trim(), next);
      setOptions({ ...defaults, ...(saved.feishu_options ?? next) });
      setChats(allowed.join(', '));
      setSecret(''); setPair(undefined); setEditing(false); onSaved(saved);
    } catch (cause) {
      setError(userErrorMessage(cause, { summary: t('channels.actionFailed') }));
    } finally { setBusy(false); }
  }

  async function generate() {
    setBusy(true); setError(''); setPair(undefined);
    try { setPair(await pairFeishu(channel.id)); }
    catch (cause) { setError(userErrorMessage(cause, { summary: t('channels.actionFailed') })); }
    finally { setBusy(false); }
  }

  async function copy(value: string) {
    try {
      await navigator.clipboard.writeText(value);
      toast.success(t('notification.copied'));
    } catch { toast.error(t('notification.copyFailed')); }
  }

  const pending = channel.status === 'pending_binding';
  return <Dialog key={editing ? 'credentials' : 'pairing'} open title={t('channels.feishuConnect')} onClose={busy ? undefined : onClose}
    className="feishu-dialog"
    headerActions={<a className="feishu-console" href="https://open.feishu.cn/app" target="_blank" rel="noreferrer"
      aria-label={t('channels.console')} title={t('channels.console')}>
      <span>{t('channels.console')}</span><ExternalLink size={14} />
    </a>}
    closeLabel={t('common.close')} closeOnBackdrop={false} busy={busy}
    footer={<>
      {!editing && <Button disabled={busy} onClick={() => { setError(''); setEditing(true); }}>{t('channels.credentials')}</Button>}
      <Button disabled={busy} onClick={onClose}>{t('common.close')}</Button>
      {editing && <Button type="submit" form="feishu-settings" variant="primary" disabled={busy}
        icon={busy ? <LoaderCircle size={15} className="is-spinning" /> : null}>{t('channels.saveConnect')}</Button>}
    </>}>
    <div className="form-grid feishu-setup">
      <div className="feishu-binding">
        <strong>{channel.name}</strong>
        <ChannelBinding channel={channel} />
      </div>
      {editing ? <form id="feishu-settings" className="form-grid" onSubmit={(event) => void submit(event)}>
        <p className="channel-guide-note">{t('channels.setupBot')}</p>
        <FeishuSetupGuide editing groupsEnabled={options.group_mode !== 'off'} copy={copy} />
        <FormField label="App ID" htmlFor="fs-app" required>
          <input id="fs-app" value={appId} onChange={(e) => setAppId(e.target.value)} placeholder="cli_…" required readOnly={channel.configured} disabled={busy} />
        </FormField>
        <FormField label="App Secret" htmlFor="fs-secret" required={!channel.configured} hint={channel.configured ? t('channels.retainSecret') : undefined}>
          <input id="fs-secret" type="password" autoComplete="new-password" value={secret} required={!channel.configured} disabled={busy} onChange={(e) => setSecret(e.target.value)} />
        </FormField>
        <FormField label={t('channels.groupRouting')} htmlFor="fs-routing" hint={t(options.group_mode === 'off' ? 'channels.groupOffHint' : 'channels.groupSafety')}>
          <select id="fs-routing" value={options.group_mode} disabled={busy} onChange={(e) => setOptions({ ...options, group_mode: e.target.value as FeishuOptions['group_mode'] })}>
            {(['off', 'chat', 'topic', 'fixed'] as const).map((mode) => <option value={mode} key={mode}>{t(`channels.routing.${mode}`)}</option>)}
          </select>
        </FormField>
        {options.group_mode !== 'off' && <FormField label={t('channels.allowedChats')} htmlFor="fs-chats" required hint={t(options.group_mode === 'fixed' ? 'channels.fixedHint' : 'channels.groupHint')}>
          <textarea id="fs-chats" rows={options.group_mode === 'fixed' ? 1 : 2} value={chats} placeholder="oc_…" required disabled={busy} onChange={(e) => setChats(e.target.value)} />
        </FormField>}
        {validChats.length > 0 && <FeishuChatLabels options={options} chats={validChats} disabled={busy} onChange={setOptions} />}
        <FeishuAccess options={options} chats={validChats} disabled={busy} onChange={setOptions} />
        <details className="channel-guide">
          <summary>{t('channels.permissions')}<ChevronDown size={16} /></summary>
          <div className="form-grid two-column">
            {(['cards', 'progress', 'sessions', 'shortcuts', 'approvals'] as const).map((key) => <label key={key}>
              <input type="checkbox" disabled={busy || (key === 'progress' && !options.cards)}
                checked={options[key] && (key !== 'progress' || options.cards)}
                onChange={(e) => setOptions({ ...options, [key]: e.target.checked })} /> {t(`channels.feishuPermissions.${key}`)}
            </label>)}
          </div>
        </details>
      </form> : <>
        <div className="feishu-identity"><span className={`channel-status channel-status-${channel.status}`} role="status">{t(`channels.states.${channel.status}`)}</span> {channel.feishu_app_id}</div>
        {channel.last_error && <p className="channel-inline-error" role="alert">{channel.last_error}</p>}
        {channel.connected && <p className="channel-guide-note">{t('channels.access.summary', {
          count: options.members.length, target: feishuNotificationTarget(options, t),
        })}</p>}
        <FeishuSetupGuide editing={false} groupsEnabled={options.group_mode !== 'off'} copy={copy} />
        {channel.connected ? <p>{t('channels.paired')}</p> : <>
          <p>{t('channels.pairHint')}</p>
          {pair && pending && <div className="feishu-pair-command">
            <code>/bind {pair.code}</code>
            <Button size="sm" icon={<Copy size={14} />} onClick={() => void copy(`/bind ${pair.code}`)}>{t('chat.copy')}</Button>
          </div>}
          <Button variant={pair ? 'secondary' : 'primary'} disabled={busy || !pending} onClick={() => void generate()}>{t(pair ? 'channels.refreshPair' : 'channels.generatePair')}</Button>
        </>}
      </>}
      {error && <p role="alert" className="channel-inline-error">{error}</p>}
    </div>
  </Dialog>;
}
