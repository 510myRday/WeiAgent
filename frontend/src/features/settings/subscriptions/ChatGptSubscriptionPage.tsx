import { useEffect, useRef, useState } from 'react';
import { CheckCircle2, ChevronDown, ExternalLink, LogOut } from 'lucide-react';
import { chatGpt } from '../../../api/chatgpt';
import type { ChatGptStatus } from '../../../api/chatgpt';
import { Button, Dialog, useFeedback } from '../../../components/ui';
import { useI18n } from '../../../i18n';
import { SubscriptionModels } from './SubscriptionModels';
import { ProxyPickerDialog } from '../web-search/ProxyPickerDialog';
import type { SubscriptionPageProps } from './index';

type LoginLink = { id: string; url: string };

export function ChatGptSubscriptionPage({
  provider, onCreate, onUpdate, ipProxies, isLoadingIpProxies, onOpenIpProxies,
}: SubscriptionPageProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [link, setLink] = useState<LoginLink>();
  const [busy, setBusy] = useState(false);
  const [pickProxy, setPickProxy] = useState(false);
  const [draftProxy, setDraftProxy] = useState<string | null>(null);
  const proxy = provider ? provider.proxy_url ?? null : draftProxy;
  const proxyName = ipProxies.find((item) => item.url === proxy)?.name;

  async function selectProxy(url: string | null) {
    setPickProxy(false);
    if (!provider) {
      setDraftProxy(url);
      return;
    }
    setBusy(true);
    try {
      await onUpdate(provider.id, { proxy_url: url });
    } catch {
      toast.error(t('error.providerSaveFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function login() {
    // Open synchronously during the click so popup blockers allow the redirect.
    const popup = window.open('about:blank', '_blank');
    if (popup) popup.opener = null;
    setBusy(true);
    try {
      const current = provider ?? await onCreate({
        provider_type: 'chatgpt_subscription',
        name: t('provider.template.chatgpt.name'),
        base_url: 'https://api.openai.com/v1', proxy_url: proxy,
        api_keys: [], key_strategy: 'failover', models: [], model_configs: [],
      });
      const { url } = await chatGpt.login(current.id);
      if (new URL(url).origin !== 'https://auth.openai.com') throw new Error(t('provider.chatgpt.failed'));
      setLink({ id: current.id, url });
      if (popup && !popup.closed) popup.location.replace(url);
    } catch (error) {
      popup?.close();
      toast.error(error instanceof Error ? error.message : t('provider.chatgpt.failed'));
    } finally {
      setBusy(false);
    }
  }

  return (
    <>
      <Account
        key={provider?.id ?? 'new'}
        provider={provider}
        onUpdate={onUpdate}
        onLogin={login}
        busy={busy}
        url={link && link.id === provider?.id ? link.url : undefined}
        proxyLabel={proxy ? proxyName ?? t('tools.webSearch.proxyNotInList') : t('provider.chatgpt.defaultNetwork')}
        onChooseProxy={() => setPickProxy(true)}
      />
      {pickProxy && (
        <ProxyPickerDialog
          description={t('provider.chatgpt.proxyHint')}
          value={proxy}
          ipProxies={ipProxies}
          isLoading={isLoadingIpProxies}
          onSelect={selectProxy}
          onClose={() => setPickProxy(false)}
          onOpenIpProxies={() => { setPickProxy(false); onOpenIpProxies(); }}
        />
      )}
    </>
  );
}

type AccountProps = Pick<SubscriptionPageProps, 'provider' | 'onUpdate'> & {
  busy: boolean;
  onLogin: () => void;
  url?: string;
  proxyLabel: string;
  onChooseProxy: () => void;
};

function Account({ provider, onUpdate, onLogin, busy, url, proxyLabel, onChooseProxy }: AccountProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const id = provider?.id;
  const [status, setStatus] = useState<ChatGptStatus>();
  const [revision, setRevision] = useState(0);
  const [working, setWorking] = useState(false);
  const [failed, setFailed] = useState(false);
  const [name, setName] = useState(provider?.name ?? '');
  const disabled = busy || working;
  const signedIn = status?.signed_in;
  const pending = status?.pending;
  const exchanging = pending && status?.exchanging;
  const error = status?.error?.replace(/^invalid request: /, '');
  const networkFailure = error && /Could not connect|authorization request|signing keys/.test(error);
  const timedOut = error && /ChatGPT (callback|sign-in) timed out/.test(error);

  useEffect(() => {
    if (!id || busy || working) return;
    let active = true;
    let timer: number | undefined;
    async function check(providerId: string) {
      try {
        const next = await chatGpt.status(providerId);
        if (!active) return;
        setFailed(false);
        setStatus(next);
        if (next.pending) timer = window.setTimeout(() => void check(providerId), 1200);
      } catch {
        if (active) setFailed(true);
      }
    }
    void check(id);
    const resume = () => setRevision((value) => value + 1);
    window.addEventListener('focus', resume);
    return () => {
      active = false;
      window.clearTimeout(timer);
      window.removeEventListener('focus', resume);
    };
  }, [id, url, revision, busy, working]);

  async function disconnect() {
    if (!id) return;
    setWorking(true);
    try {
      if (pending) {
        await chatGpt.cancel(id);
      } else {
        const result = await chatGpt.logout(id);
        if (!result.revoked) toast.warning(t('provider.chatgpt.revokeWarning'));
      }
      setStatus(undefined);
    } catch {
      toast.error(t('provider.chatgpt.failed'));
    } finally {
      setWorking(false);
    }
  }

  async function rename() {
    if (!id || !name.trim() || name.trim() === provider?.name) {
      setName(provider?.name ?? '');
      return;
    }
    try {
      await onUpdate(id, { name: name.trim() });
    } catch {
      setName(provider?.name ?? '');
      toast.error(t('error.providerSaveFailed'));
    }
  }

  return (
    <section className="chatgpt-subscription" aria-label={t('provider.template.chatgpt.name')}>
      {id && signedIn && !pending && <PlanWelcome id={id} />}
      <div className="form-card chatgpt-account">
        <div className="chatgpt-row chatgpt-header">
          <div className="chatgpt-identity">
            <img src="/model-providers/openai.svg" width="40" height="40" alt="" />
            <div className="chatgpt-copy">
              <div className="chatgpt-row">
                <h3>{t('provider.template.chatgpt.name')}</h3>
                <span className={signedIn && !pending ? 'mini-status-badge status-badge--success' : 'mini-status-badge'} role="status">
                  {signedIn && !pending && <CheckCircle2 size={13} />}
                  {t(exchanging ? 'provider.chatgpt.exchanging' : pending ? 'provider.chatgpt.waiting' : signedIn ? 'provider.chatgpt.connected'
                    : id && !status && !failed ? 'sidebar.loading' : 'provider.chatgpt.disconnected')}
                </span>
              </div>
              <p>{status?.email ?? t('provider.template.chatgpt.description')}</p>
            </div>
          </div>
          <div className="chatgpt-actions">
            {failed ? (
              <Button onClick={() => setRevision((value) => value + 1)}>{t('common.retry')}</Button>
            ) : pending ? (
              <>
                {url && !exchanging && <a href={url} target="_blank" rel="noreferrer">{t('provider.chatgpt.reopen')} <ExternalLink size={14} /></a>}
                <Button disabled={disabled} onClick={disconnect}>{t('common.cancel')}</Button>
              </>
            ) : (
              <>
                {signedIn && (
                  <a href="https://chatgpt.com/settings/usage" target="_blank" rel="noreferrer">
                    {t('provider.chatgpt.manage')} <ExternalLink size={14} />
                  </a>
                )}
                <Button variant={signedIn ? 'secondary' : 'primary'} disabled={disabled || (!!id && !status)} onClick={onLogin}>
                  {t(signedIn ? 'provider.chatgpt.reauthorize' : 'provider.chatgpt.continue')}
                </Button>
                {signedIn && <Button variant="ghost" icon={<LogOut size={15} />} disabled={disabled} onClick={disconnect}>{t('provider.chatgpt.logout')}</Button>}
              </>
            )}
          </div>
        </div>
        {error && (
          <p role="alert">{networkFailure ? t('provider.chatgpt.networkFailed')
            : timedOut ? t('provider.chatgpt.timeout') : error}</p>
        )}
        {failed && <p role="alert">{t('provider.chatgpt.failed')}</p>}
        {(!signedIn || pending) && (
          <p>{t(exchanging ? 'provider.chatgpt.validating' : pending ? 'provider.chatgpt.return' : 'provider.chatgpt.permission')}</p>
        )}
        {id && pending && !exchanging && <CallbackFallback id={id} onSubmit={() => setRevision((value) => value + 1)} />}
        <div className="chatgpt-fields">
          {provider && (
            <label className="chatgpt-field">
              {t('provider.chatgpt.nickname')}
              <input value={name} onChange={(e) => setName(e.target.value)} onBlur={rename} />
            </label>
          )}
          <div className="chatgpt-field">
            <span id="chatgpt-proxy-label">{t('provider.chatgpt.proxy')}</span>
            <Button aria-haspopup="dialog" aria-describedby="chatgpt-proxy-label" onClick={onChooseProxy} disabled={disabled || pending}>
              {proxyLabel} <ChevronDown size={15} />
            </Button>
          </div>
        </div>
      </div>
      {provider && signedIn && !pending && (
        <SubscriptionModels provider={provider} onUpdate={onUpdate} disabled={disabled} />
      )}
    </section>
  );
}

// Only used if the local browser cannot reach the loopback listener. The
// single-use URL must never enter the provider draft, local storage or logs.
function CallbackFallback({ id, onSubmit }: { id: string; onSubmit: () => void }) {
  const { t } = useI18n();
  const [failed, setFailed] = useState(false);
  const [sending, setSending] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  async function submit() {
    if (!input.current || sending) return;
    const url = input.current.value.trim();
    input.current.value = '';
    setSending(true);
    try {
      await chatGpt.callback(id, url);
      onSubmit();
    } catch {
      setFailed(true);
    } finally {
      setSending(false);
    }
  }
  return (
    <details className="chatgpt-fallback">
      <summary>{t('provider.chatgpt.manual')}</summary>
      <p>{t('provider.chatgpt.manualHint')}</p>
      <div className="chatgpt-row">
        <input ref={input} type="password" autoComplete="off" spellCheck={false}
          aria-label={t('provider.chatgpt.callbackUrl')} placeholder="http://127.0.0.1:…/auth/callback?…"
          disabled={sending} onChange={() => setFailed(false)} />
        <Button disabled={sending} onClick={submit}>{t('provider.chatgpt.submitCallback')}</Button>
      </div>
      {failed && <p role="alert">{t('provider.chatgpt.invalidCallback')}</p>}
    </details>
  );
}

function PlanWelcome({ id }: { id: string }) {
  const { t } = useI18n();
  const key = 'weiagent:chatgpt:welcome:' + id;
  const [open, setOpen] = useState(() => localStorage.getItem(key) !== 'seen');
  function close() {
    setOpen(false);
    localStorage.setItem(key, 'seen');
  }
  return (
    <Dialog open={open} onClose={close} size="sm" title={t('provider.chatgpt.using')}
      closeLabel={t('common.close')} icon={<CheckCircle2 size={20} />}
      footer={<Button variant="primary" onClick={close}>{t('provider.chatgpt.gotIt')}</Button>}>
      <p>{t('provider.chatgpt.usageHint')}</p>
    </Dialog>
  );
}
