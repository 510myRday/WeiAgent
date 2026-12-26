import '../../styles/features/channels.css';
import { useCallback, useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from 'react';
import { ChevronDown, Ellipsis, LoaderCircle, Plus, QrCode, RefreshCw, Trash2 } from 'lucide-react';
import QRCode from 'qrcode';
import { connectChannel, createConversation, deleteChannel, disconnectChannel, listAgents, listChannels, listConversations, listGroups, retryChannelMessages, saveChannel, submitChannelPin } from '../../api';
import type { Agent, ChatChannel, ChatChannelPayload, ChatGroup, Conversation } from '../../types';
import { Button, Dialog, EmptyState, FormField, IconButton, PaneHeader, useFeedback } from '../../components/ui';
import { usePolling } from '../../hooks/usePolling';
import { useSessionState } from '../../hooks/useSessionState';
import { useConfirmClose } from '../../hooks/useConfirmClose';
import { useI18n } from '../../i18n';
import { userErrorMessage } from '../../utils/userError';
import { FeishuDialog } from './FeishuDialog';
import { ChannelCommandGuide } from './ChannelCommandGuide';
import { executorValue, parseTaskExecutor } from '../../utils/executor';
import { BindingSessionField, BindingTargetField, ChannelBinding, FeishuRoutingSummary } from './ChannelBinding';
import { CHANNEL_TYPES } from './channelTypes';

const EMPTY_FORM: ChatChannelPayload = { name: '', conversation_id: '', enabled: true };

function bindingIds(channel: ChatChannel) {
  return channel.group_id ? { group_id: channel.group_id } : { agent_id: channel.agent_id };
}

function ChannelActivity({ channel }: { channel: ChatChannel }) {
  const { t, locale } = useI18n();
  const [open, setOpen] = useState(false);
  const id = useId();

  function timestamp(value: string | null) {
    if (!value) return t('channels.noActivity');
    return new Intl.DateTimeFormat(locale === 'zh' ? 'zh-CN' : 'en', { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }).format(new Date(value));
  }

  return <>
    <Button size="sm" variant="ghost" className="channel-activity-toggle" aria-expanded={open}
      aria-controls={id} onClick={() => setOpen(!open)} icon={<ChevronDown size={14} />}>
      {t('channels.activityTitle')}
    </Button>
    <dl id={id} hidden={!open} className="channel-activity">
      <div><dt>{t('channels.lastReceived')}</dt><dd>{timestamp(channel.last_received_at)}</dd></div>
      <div><dt>{t('channels.lastSent')}</dt><dd>{timestamp(channel.last_sent_at)}</dd></div>
      <div><dt>{t('channels.pending')}</dt><dd>{channel.pending_messages}</dd></div>
      <div><dt>{t('channels.queuedInputs')}</dt><dd>{channel.inbound_queue.total}</dd></div>
    </dl>
  </>;
}

function ChannelExtraActions({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const id = useId();
  return <>
    <IconButton className="channel-more" size="sm" label={t('ux.more')} aria-controls={id}
      aria-expanded={open} active={open} onClick={() => setOpen(!open)}>
      <Ellipsis size={17} />
    </IconButton>
    <div id={id} className="channel-extra-actions">{children}</div>
  </>;
}

export function ChannelSettings({ onCreateGroup }: { onCreateGroup?: () => void }) {
  const { t } = useI18n();
  const { toast, confirm } = useFeedback();
  const [channels, setChannels] = useState<ChatChannel[]>([]);
  const [agents, setAgents] = useState<Agent[]>([]);
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState('');
  const [busy, setBusy] = useState('');
  const [typePickerOpen, setTypePickerOpen] = useState(false);
  const [selectedKind, setSelectedKind] = useState<ChatChannel['kind']>('weixin');
  const [editor, setEditor] = useSessionState<{ id?: string } | null>('channel-editor', null);
  const [form, setForm] = useSessionState<ChatChannelPayload>('channel-form', EMPTY_FORM);
  const scope = executorValue(form.agent_id, form.group_id);
  const hasTarget = form.group_id ? groups.some((g) => g.id === form.group_id) : agents.some((a) => a.id === form.agent_id);
  const [sessions, setSessions] = useState<Conversation[]>([]);
  const [sessionsLoading, setSessionsLoading] = useState(false);
  const [sessionsError, setSessionsError] = useState('');
  const [newTitle, setNewTitle] = useSessionState('channel-new-title', '');
  const [sessionsRetry, setSessionsRetry] = useState(0);
  const [formError, setFormError] = useState('');
  const [feishuId, setFeishuId] = useState('');
  const feishuChannel = channels.find((c) => c.id === feishuId);
  const feishuEditor = form.kind === 'feishu';
  const [loginId, setLoginId] = useState('');
  const [qrImage, setQrImage] = useState('');
  const [qrError, setQrError] = useState(false);
  const [pin, setPin] = useState('');
  const [pinSubmitted, setPinSubmitted] = useState(false);
  const [loginMode, setLoginMode] = useState<'self' | 'other'>('self');
  const [verifyPin, setVerifyPin] = useState(false);
  const [freshLogin, setFreshLogin] = useState(false);
  const alive = useRef(true);
  const refreshFlight = useRef(false);
  const loginChannel = channels.find((c) => c.id === loginId);
  const loginStatus = loginChannel?.login_status ?? null;
  const expired = Boolean(loginChannel?.login_expires_at && Date.parse(loginChannel.login_expires_at) <= Date.now());
  const pinRequired = Boolean(loginStatus?.includes('need_verifycode'));
  const awaitingRealname = loginStatus === 'realname_pending' || loginStatus === 'authorizing';
  const loginPayload = loginChannel?.auth_url || loginChannel?.qr_content;
  const loginSetup = !loginStatus || freshLogin;
  const loginRejected = loginStatus === 'auth_rejected' || loginStatus === 'auth_invalid';
  const alreadyBound = loginStatus === 'binded_redirect';

  const refresh = useCallback(async (initial = false) => {
    if (refreshFlight.current) return;
    refreshFlight.current = true;
    try {
      const [next, nextGroups, nextAgents] = await Promise.all([listChannels(), listGroups(), listAgents()]);
      if (!alive.current) return;
      setChannels(next); setGroups(nextGroups); setAgents(nextAgents); setLoadError('');
    } catch (cause) {
      if (alive.current && initial) setLoadError(userErrorMessage(cause, { summary: t('channels.loadFailed') }));
    } finally { refreshFlight.current = false; if (alive.current) setLoading(false); }
  }, [t]);

  useEffect(() => {
    alive.current = true;
    void refresh(true);
    return () => { alive.current = false; };
  }, [refresh]);
  usePolling(() => refresh(), 2000, true, false);

  useEffect(() => {
    let cancelled = false;
    setSessions([]); setSessionsError(''); setSessionsLoading(false);
    if (!editor || !hasTarget) return;
    setSessionsLoading(true);
    listConversations(scope).then((next) => {
      if (cancelled) return;
      setSessions(next);
    }).catch((cause) => { if (!cancelled) setSessionsError(userErrorMessage(cause, { summary: t('channels.sessionsFailed') })); })
      .finally(() => { if (!cancelled) setSessionsLoading(false); });
    return () => { cancelled = true; };
  }, [editor, scope, hasTarget, t, sessionsRetry]);

  useEffect(() => {
    let cancelled = false;
    setQrImage(''); setQrError(false);
    if (!loginPayload) return;
    QRCode.toDataURL(loginPayload, { width: 256, margin: 2, errorCorrectionLevel: 'M' })
      .then((data) => { if (!cancelled) setQrImage(data); })
      .catch(() => { if (!cancelled) setQrError(true); });
    return () => { cancelled = true; };
  }, [loginPayload]);

  useEffect(() => { setPin(''); setPinSubmitted(false); }, [loginId, loginChannel?.login_status]);

  function openEditor(channel?: ChatChannel) {
    setTypePickerOpen(false);
    const kind = channel?.kind ?? selectedKind;
    const initial = kind === 'feishu' ? { ...EMPTY_FORM, kind, name: t('channels.feishuDefault') } : { ...EMPTY_FORM, name: t('channels.defaultName') };
    setForm(channel ? { kind, name: channel.name, ...bindingIds(channel), conversation_id: channel.conversation_id, enabled: channel.enabled } : initial);
    setNewTitle(''); setFormError(''); setEditor(channel ? { id: channel.id } : {});
  }

  async function action(key: string, operation: () => Promise<unknown>) {
    if (busy) return;
    setBusy(key);
    try { await operation(); await refresh(); }
    catch (cause) { toast.error(userErrorMessage(cause, { summary: t('channels.actionFailed') })); }
    finally { if (alive.current) setBusy(''); }
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!editor || !canSave) return;
    setBusy('save'); setFormError('');
    try {
      let conversationId = form.conversation_id;
      if (conversationId === '__new__') {
        const created = await createConversation(scope, { title: newTitle.trim() || t(feishuEditor ? 'channels.feishuSession' : 'channels.defaultSession') });
        conversationId = created.id;
        // Keep the created ID if saving the channel fails; retrying must not create another conversation.
        setSessions((current) => [created, ...current]); setForm((current) => ({ ...current, conversation_id: conversationId }));
      }
      const saved = await saveChannel({ ...form, name: form.name.trim(), conversation_id: conversationId }, editor.id);
      setChannels((current) => [...current.filter((c) => c.id !== saved.id), saved]);
      if (!editor.id && saved.kind === 'feishu') setFeishuId(saved.id);
      setEditor(null); toast.success(t('channels.saved'));
    } catch (cause) { setFormError(userErrorMessage(cause, { summary: t('channels.saveFailed') })); }
    finally { if (alive.current) setBusy(''); }
  }

  function openLogin(channel: ChatChannel) {
    setLoginMode(channel.binding_mode ?? 'self');
    setVerifyPin(channel.verify_pin);
    // Always start at the setup step. After "start" the backend either
    // resumes an equivalent live QR or replaces a terminal/previous login.
    setFreshLogin(true);
    setLoginId(channel.id);
  }

  async function connect(channel: ChatChannel, mode = loginMode, pinFlag = verifyPin) {
    await action(channel.id, async () => {
      const next = await connectChannel(channel.id, { bind_owner_mode: mode, verify_pin: pinFlag });
      setChannels((current) => current.map((c) => c.id === next.id ? next : c));
      setFreshLogin(false);
      setLoginId(channel.id);
    });
  }

  const editorBusy = busy === 'save';
  const requestEditorClose = useConfirmClose(() => {
    const original = channels.find((channel) => channel.id === editor?.id);
    return original ? form.name !== original.name || scope !== executorValue(original.agent_id, original.group_id) || form.conversation_id !== original.conversation_id : Boolean(scope || form.conversation_id || newTitle || form.name !== t(feishuEditor ? 'channels.feishuDefault' : 'channels.defaultName'));
  }, editorBusy, () => setEditor(null));
  const needsTarget = !loading && !loadError && !agents.length && !groups.length;
  const bindingHint = editor?.id
    ? (feishuEditor ? 'channels.editFeishuHint' : 'channels.editHint')
    : (feishuEditor ? 'channels.feishuEditor' : 'channels.editorDescription');
  const canSave = Boolean(form.name.trim() && hasTarget
    && (form.conversation_id === '__new__' || sessions.some((item) => item.id === form.conversation_id))
    && !sessionsLoading && !sessionsError && !busy);
  return (
    <div className="channel-page">
      <ChannelCommandGuide />
      {channels.length > 0 && <PaneHeader variant="section" title={t('channels.listTitle')} actions={
        <Button variant="primary" icon={<Plus size={16} />} onClick={() => setTypePickerOpen(true)} disabled={loading || Boolean(busy) || Boolean(loadError)}>{t('channels.add')}</Button>
      } />}
      {loading ? <div className="channel-loading" role="status"><LoaderCircle size={20} className="is-spinning" />{t('channels.loading')}</div>
        : loadError ? <div className="form-card channel-error" role="alert"><p>{loadError}</p><Button onClick={() => void refresh(true)}>{t('common.retry')}</Button></div>
          : channels.length === 0 ? <div className="form-card channel-empty"><EmptyState title={t('channels.emptyTitle')} description={t('channels.emptyDescription')} action={<Button variant="primary" icon={<Plus size={16} />} onClick={() => setTypePickerOpen(true)}>{t('channels.add')}</Button>} /></div>
            : <div className="channel-groups">{CHANNEL_TYPES.map((type) => {
              const typeChannels = channels.filter((channel) => channel.kind === type.kind);
              if (!typeChannels.length) return null;
              return <section className="form-card channel-group" key={type.kind} aria-label={t(type.label)}>
                <div className="channel-group-heading">
                  <img className="channel-brand-icon" src={type.iconSrc} alt="" />
                  <h3>{t(type.label)}</h3>
                  <span>{t('channels.connectionCount', { count: typeChannels.length })}</span>
                </div>
                <div className="channel-list">{typeChannels.map((channel) => (
                  <article className="channel-card" key={channel.id} aria-label={channel.name}>
                    <div className="channel-card-heading">
                      <h4 className="channel-identity">{channel.name}</h4>
                      <span className={`channel-status channel-status-${channel.status}`}>{t(`channels.states.${channel.status}`, undefined, t('common.unknown'))}</span>
                    </div>
                    <ChannelBinding channel={channel} />
                    <FeishuRoutingSummary channel={channel} />
                    <div className="channel-row-actions">
                      <Button size="sm" onClick={() => openEditor(channel)} disabled={Boolean(busy)}>{t('channels.editBinding')}</Button>
                      <Button size="sm" variant={channel.connected && channel.status !== 'expired' ? 'secondary' : 'primary'} icon={busy === channel.id ? <LoaderCircle size={15} className="is-spinning" /> : null} disabled={Boolean(busy) || !channel.binding_valid} onClick={() => channel.kind === 'feishu' ? setFeishuId(channel.id) : openLogin(channel)}>{t(channel.kind === 'feishu' ? 'channels.feishuConnect' : channel.connected ? 'channels.reconnect' : 'channels.connect')}</Button>
                      <ChannelExtraActions>
                        {(channel.configured ?? channel.connected) ? <Button size="sm" variant="ghost" disabled={Boolean(busy)} onClick={() => void action(channel.id, () => saveChannel({ name: channel.name, ...bindingIds(channel), conversation_id: channel.conversation_id, enabled: !channel.enabled }, channel.id))}>{t(channel.enabled ? 'channels.pause' : 'channels.resume')}</Button> : null}
                        {(channel.configured ?? channel.connected) ? <Button size="sm" variant="ghost" disabled={Boolean(busy)} onClick={() => void (async () => { if (await confirm({ title: t('channels.disconnectTitle'), message: t('channels.disconnectDescription'), confirmLabel: t('channels.disconnect'), tone: 'danger' })) await action(channel.id, () => disconnectChannel(channel.id)); })()}>{t('channels.disconnect')}</Button> : null}
                        <IconButton size="sm" variant="ghost" className="channel-delete" label={t('channels.delete')} disabled={Boolean(busy)} onClick={() => void (async () => { if (await confirm({ title: t('channels.deleteTitle'), message: t('channels.deleteDescription'), confirmLabel: t('common.delete'), tone: 'danger' })) await action(channel.id, () => deleteChannel(channel.id)); })()}><Trash2 size={15} /></IconButton>
                      </ChannelExtraActions>
                    </div>
                    {channel.last_error ? <p className="channel-inline-error" role="status">{channel.last_error}</p> : null}
                    {channel.failed_messages > 0 && <div className="channel-retry"><Button size="sm" disabled={Boolean(busy)} onClick={() => void action(channel.id, () => retryChannelMessages(channel.id))}>{t('channels.retryMessages', { count: channel.failed_messages })}</Button></div>}
                    <ChannelActivity channel={channel} />
                    {channel.inbound_queue.total > 0 ? <section className="channel-queue" aria-label={t('channels.queueTitle')}>
                      <div className="channel-queue-heading"><strong>{t('channels.queueTitle')}</strong><span>{t('channels.queueTotal', { count: channel.inbound_queue.total })}</span></div>
                      <ol className="channel-queue-list">
                        {channel.inbound_queue.items.map((item, index) => <li className="channel-queue-item" key={item.key}>
                          <span className="channel-queue-index" aria-hidden="true">{index + 1}</span>
                          <span className="channel-queue-preview" title={item.preview || t('channels.queueAttachmentOnly')}>{item.preview || t('channels.queueAttachmentOnly')}</span>
                          {item.attachment_count > 0 ? <span className="channel-queue-attachments">{t('channels.queueAttachments', { count: item.attachment_count })}</span> : null}
                        </li>)}
                      </ol>
                      {channel.inbound_queue.total > channel.inbound_queue.items.length ? <p className="channel-queue-more">{t('channels.queueMore', { count: channel.inbound_queue.total - channel.inbound_queue.items.length })}</p> : null}
                    </section> : null}
                  </article>
                ))}</div></section>;
            })}</div>}
      <Dialog open={typePickerOpen} title={t('channels.add')} description={t('channels.chooseType')} closeLabel={t('common.close')} onClose={() => setTypePickerOpen(false)} footer={<><Button onClick={() => setTypePickerOpen(false)}>{t('common.cancel')}</Button><Button variant="primary" onClick={() => openEditor()}>{t('channels.configureBinding')}</Button></>}>
        <fieldset className="channel-type-picker"><legend>{t('channels.type')}</legend>{CHANNEL_TYPES.map((type) => <label className={`channel-type-option${selectedKind === type.kind ? ' is-selected' : ''}`} key={type.kind}>
          <input type="radio" name="channel-type" value={type.kind} aria-label={t(type.label)} checked={selectedKind === type.kind} onChange={() => setSelectedKind(type.kind)} />
          <img className="channel-brand-icon" src={type.iconSrc} alt="" /><span className="channel-type-copy"><strong>{t(type.label)}</strong><span>{t(type.description)}</span></span>
        </label>)}</fieldset>
      </Dialog>
      <Dialog
        open={editor !== null}
        title={t(editor?.id ? 'channels.editTitle' : feishuEditor ? 'channels.addFeishu' : 'channels.addWechat')}
        description={needsTarget ? undefined : t(bindingHint)}
        closeLabel={t('common.close')}
        onClose={editorBusy ? undefined : () => void requestEditorClose()}
        closeOnBackdrop={false}
        busy={editorBusy}
        footer={<>
          <Button disabled={editorBusy} onClick={() => void requestEditorClose()}>{t('common.cancel')}</Button>
          {needsTarget
            ? onCreateGroup && <Button variant="primary" onClick={onCreateGroup}>{t('group.create')}</Button>
            : <Button variant="primary" form="channel-form" type="submit" disabled={!canSave} icon={editorBusy ? <LoaderCircle size={15} className="is-spinning" /> : null}>{t('common.save')}</Button>}
        </>}
      >
        {needsTarget ? <p>{t('channels.noTargets')}</p> : (
          <form id="channel-form" className="form-grid" onSubmit={(event) => void save(event)}>
            <FormField label={t('channels.name')} htmlFor="channel-name" required><input id="channel-name" value={form.name} maxLength={80} required disabled={editorBusy} onChange={(event) => setForm({ ...form, name: event.target.value })} /></FormField>
            <BindingTargetField agents={agents} groups={groups} value={scope} disabled={editorBusy} onCreateGroup={onCreateGroup}
              onChange={(value) => {
                const next = parseTaskExecutor(value);
                setForm({
                  name: form.name, kind: form.kind, enabled: form.enabled, conversation_id: '',
                  ...(next?.kind === 'group' ? { group_id: next.id } : { agent_id: next?.id }),
                });
                setFormError('');
                setNewTitle('');
              }} />
            <BindingSessionField key={scope} value={form.conversation_id}
              choices={sessions} disabled={!hasTarget || editorBusy}
              loading={sessionsLoading} hint={t(feishuEditor ? 'channels.feishuSessionHint' : 'channels.sessionHint')}
              onChange={(id) => setForm({ ...form, conversation_id: id })} />
            {sessionsError ? <div className="page-recovery" role="alert"><span>{sessionsError}</span><Button type="button" onClick={() => setSessionsRetry((value) => value + 1)}>{t('common.retry')}</Button></div> : null}
            {form.conversation_id === '__new__' ? <FormField label={t('channels.sessionName')} htmlFor="channel-session-name"><input id="channel-session-name" value={newTitle} maxLength={80} placeholder={t(feishuEditor ? 'channels.feishuSession' : 'channels.defaultSession')} disabled={editorBusy} onChange={(event) => setNewTitle(event.target.value)} /></FormField> : null}
            {formError ? <p className="channel-inline-error" role="alert">{formError}</p> : null}
          </form>
        )}
      </Dialog>
      {feishuChannel && <FeishuDialog key={feishuChannel.id} channel={feishuChannel} onClose={() => setFeishuId('')} onSaved={(saved) => setChannels((current) => current.map((c) => c.id === saved.id ? saved : c))} />}
      <Dialog open={Boolean(loginId && loginChannel)} title={t('channels.loginTitle')} description={t('channels.loginDescription')} closeLabel={t('common.close')} onClose={() => setLoginId('')} size="sm">
        {loginChannel?.connected && loginStatus === 'connected' && !freshLogin ? <div className="channel-login-result" role="status"><h3>{t('channels.loginSuccess')}</h3><p>{t('channels.loginSuccessHint')}</p><Button variant="primary" onClick={() => setLoginId('')}>{t('common.close')}</Button></div>
          : loginSetup || loginRejected || alreadyBound ? <div className="channel-login">
            {alreadyBound ? <div className="channel-login-result" role="status"><h3>{t('channels.alreadyBoundTitle')}</h3><p>{t('channels.alreadyBoundHint')}</p></div> : null}
            {loginRejected ? <p className="channel-inline-error" role="alert">{t(loginStatus === 'auth_invalid' ? 'channels.authInvalid' : 'channels.authRejected')}</p> : null}
            <div className="form-grid">
              <FormField label={t('channels.bindMode')} htmlFor="channel-bind-mode" hint={t(loginMode === 'other' ? 'channels.bindOtherHint' : 'channels.bindSelfHint')}>
                <select id="channel-bind-mode" value={loginMode} disabled={Boolean(busy)} onChange={(event) => setLoginMode(event.target.value as 'self' | 'other')}>
                  <option value="self">{t('channels.bindSelf')}</option>
                  <option value="other">{t('channels.bindOther')}</option>
                </select>
              </FormField>
              <label className="channel-verify-pin"><input type="checkbox" checked={verifyPin} disabled={Boolean(busy)} onChange={(event) => setVerifyPin(event.target.checked)} /><span>{t('channels.verifyPin')}</span><small>{t('channels.verifyPinHint')}</small></label>
            </div>
            {loginChannel?.last_error ? <p className="channel-inline-error" role="alert">{loginChannel.last_error}</p> : null}
            <Button variant="primary" icon={busy === loginChannel?.id ? <LoaderCircle size={15} className="is-spinning" /> : <QrCode size={15} />} disabled={Boolean(busy) || !loginChannel} onClick={() => { if (loginChannel) void connect(loginChannel, loginMode, verifyPin); }}>{t(loginMode === 'other' ? 'channels.startRealname' : 'channels.startQr')}</Button>
          </div>
          : <div className="channel-login">
            <div className={`channel-qr${expired ? ' is-expired' : ''}`}>
              {qrImage && !expired ? <img src={qrImage} width={256} height={256} alt={t(awaitingRealname ? 'channels.realnameQrAlt' : 'channels.qrAlt')} /> : <div className="channel-qr-placeholder">{expired || qrError ? <QrCode size={36} /> : <LoaderCircle size={26} className="is-spinning" />}</div>}
            </div>
            <p role="status">{t(expired || loginStatus === 'expired' ? 'channels.qrExpired' : qrError ? 'channels.qrFailed' : awaitingRealname ? 'channels.realnameHint' : loginStatus === 'scaned' ? 'channels.confirmOnPhone' : 'channels.scanHint')}</p>
            {pinRequired && !expired ? <form className="channel-pin" onSubmit={(event) => { event.preventDefault(); if (loginChannel) void action('pin', async () => { await submitChannelPin(loginChannel.id, pin); setPin(''); setPinSubmitted(true); }); }}><FormField label={t('channels.pin')} htmlFor="channel-pin"><input id="channel-pin" value={pin} inputMode="numeric" pattern="[0-9]{4,12}" maxLength={12} autoComplete="one-time-code" required onChange={(event) => { setPin(event.target.value.replace(/\D/g, '')); setPinSubmitted(false); }} /></FormField><Button variant="primary" type="submit" disabled={Boolean(busy) || pin.length < 4 || pinSubmitted}>{t(pinSubmitted ? 'channels.pinSubmitted' : 'channels.submitPin')}</Button></form> : null}
            {loginStatus === 'need_verifycode_retry' ? <p className="channel-inline-error" role="alert">{t('channels.pinRejected')}</p> : null}
            {loginChannel?.last_error ? <p className="channel-inline-error" role="alert">{loginChannel.last_error}</p> : null}
            <div className="channel-actions">
              {expired || loginStatus === 'expired' || qrError ? <Button icon={<RefreshCw size={16} />} disabled={Boolean(busy)} onClick={() => { if (loginChannel) void connect(loginChannel, loginChannel.binding_mode ?? loginMode, loginChannel.verify_pin); }}>{t('channels.refreshQr')}</Button> : null}
            </div>
          </div>}
      </Dialog>
    </div>
  );
}
