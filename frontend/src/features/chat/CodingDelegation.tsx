import { useEffect, useState } from 'react';
import { Bot, ExternalLink, LoaderCircle, Square } from 'lucide-react';
import { answerDelegation, readCodingAgentCapabilities, stopDelegation } from '../../api/codingAgent';
import { CodingModelOptions } from './CodingModelOptions';
import { CodingModelSelect } from './CodingModelSelect';
import { Button } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { CodingAgentCapabilities, CodingAgentToolConfig, CodingDelegation, CodingQuestion, CodingSelection } from '../../toolTypes';

const terminal = new Set(['completed', 'failed', 'cancelled', 'rolled_back', 'interrupted']);

export function CodingPicker({ config, selection, change }: {
  config: CodingAgentToolConfig; selection: CodingSelection; change: (value: CodingSelection) => void;
}) {
  const { t } = useI18n();
  const [caps, setCaps] = useState<CodingAgentCapabilities>();
  const [error, setError] = useState('');
  const server = config.mcp_server_id;
  const continuing = selection.thread && selection.thread !== 'new';
  useEffect(() => {
    if (!server || continuing) return;
    let disposed = false;
    void readCodingAgentCapabilities(server, config.model || undefined).then(next => {
      if (!disposed) { setCaps(next); setError(''); }
    }).catch(cause => { if (!disposed) { setCaps(undefined); setError(String(cause)); } });
    return () => { disposed = true; };
  }, [server, config.model, continuing]);
  const available = caps?.providers.filter(p => !p.constraints?.length && p.models.length);
  const provider = selection.provider || config.provider_instance_id || caps?.inherited_provider_instance_id || (available?.length === 1 ? available[0].provider_instance_id : '');
  const current = caps?.providers.find(p => p.provider_instance_id === provider);
  const model = selection.model || (provider === config.provider_instance_id ? config.model : null)
    || (provider === caps?.inherited_provider_instance_id ? caps.inherited_model : null)
    || (current?.models.length === 1 && !current.omitted_models ? current.models[0].id : '');
  const selectedModel = current?.models.find(m => m.id === model);
  const options = selection.model_options ?? (provider === config.provider_instance_id && model === config.model ? config.model_options : undefined);
  if (continuing) return <div className="coding-picker">
    <span>{t('tools.codingAgent.continueHint')}</span>
    <Button type="button" variant="ghost" size="sm" onClick={() => change({ thread: 'new' })}>{t('tools.codingAgent.newTask')}</Button>
  </div>;
  return <div className="coding-picker">
    <span>{t('tools.codingAgent.once')}</span>
    <select aria-label={t('tools.codingAgent.project')} value={selection.project || config.project_id || (caps?.projects.length === 1 ? caps.projects[0].id : '')} onChange={e => change({ ...selection, project: e.target.value })}>
      <option value="" disabled>{t('tools.codingAgent.project')}</option>
      {caps?.projects.map(p => <option key={p.id} value={p.id} title={p.workspace_root ?? ''}>{p.title}</option>)}
    </select>
    <select aria-label={t('tools.codingAgent.provider')} value={provider} onChange={e => { change({ ...selection, provider: e.target.value, model: undefined, model_options: undefined }); }}>
      <option value="" disabled>{t('tools.codingAgent.selectProvider')}</option>
      {available?.map(p => <option key={p.provider_instance_id} value={p.provider_instance_id}>{p.display_name || p.provider_instance_id}{p.display_name && p.provider_instance_id !== p.driver_kind ? ' · ' + p.provider_instance_id : ''}</option>)}
    </select>
    <CodingModelSelect provider={current} settingsUrl={caps?.providers_url} value={model} disabled={!current}
      onSelect={id => change({ ...selection, provider, model: id, model_options: undefined })} />
    {selectedModel && <CodingModelOptions model={selectedModel} group="composer" values={options}
      onChange={model_options => change({ ...selection, provider, model, model_options })} />}
    <select aria-label={t('tools.codingAgent.runtimeMode')} value={selection.runtime_mode || config.runtime_mode} onChange={e => change({ ...selection, runtime_mode: e.target.value as CodingSelection['runtime_mode'] })}>
      <option value="approval-required">{t('tools.codingAgent.approvalRequired')}</option>
      {config.allow_full_access && <option value="full-access" disabled={Boolean((caps?.runtime_mode && caps.runtime_mode !== 'full-access') || (current?.runtime_modes.length && !current.runtime_modes.includes('full-access')))}>{t('tools.codingAgent.fullAccess')}</option>}
    </select>
    {error && <span role="alert">{error}</span>}
  </div>;
}

function Question({ q }: { q: CodingQuestion }) {
  const { t } = useI18n();
  return <fieldset>
    <legend>{q.question}</legend>
    {q.options.map(o => <label key={o.value ?? o.label}>
      <input type={q.multiSelect ? 'checkbox' : 'radio'} name={q.id} value={o.value ?? o.label} defaultChecked={q.initialAnswer === (o.value ?? o.label)} />
      <span>{o.label} {o.description && <small>{o.description}</small>}</span>
    </label>)}
    {(!q.options.length || q.allowCustomAnswer) && <input name={q.id} aria-label={q.question} type="text" defaultValue={!q.options.length ? q.initialAnswer : undefined} placeholder={t('tools.codingAgent.answerHint')} />}
  </fieldset>;
}

export function DelegationCard({ job, update, onContinue }: { job: CodingDelegation; update: (job: CodingDelegation) => void; onContinue?: (job: CodingDelegation) => void }) {
  const { t, locale } = useI18n();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const active = !terminal.has(job.status);
  const waiting = job.status === 'needs_approval' || job.status === 'needs_input';
  async function perform(action: () => Promise<CodingDelegation>) {
    setError(''); setBusy(true);
    try { update(await action()); } catch (cause) { setError(String(cause)); } finally { setBusy(false); }
  }
  return <section className="delegation-card">
    <div className="delegation-heading">
      <Bot size={17} /><strong>{job.title}</strong>
      <span role="status" className={waiting ? 'is-waiting' : ''}>
        {active && !waiting && <LoaderCircle size={14} className="is-spinning" />}
        {t(`tools.codingAgent.threadStatuses.${job.status}`, undefined, job.status)}
      </span>
    </div>
    <small>{[job.project.title, job.selection.instanceId, job.selection.model, t(job.runtime_mode === 'full-access' ? 'tools.codingAgent.fullAccess' : 'tools.codingAgent.approvalRequired'), new Date(job.updated_at).toLocaleString(locale)].filter(Boolean).join(' · ')}</small>
    {active && job.progress && <p>{job.progress}</p>}
    {job.error && <p role="alert">{active && t('tools.codingAgent.retrying')} {job.error}</p>}
    {job.requests.map(request => <form key={request.requestId} onSubmit={event => {
      event.preventDefault();
      const form = new FormData(event.currentTarget);
      const answers: Record<string, string | string[]> = {};
      for (const q of request.questions) {
        const values = form.getAll(q.id).map(String).map(s => s.trim()).filter(Boolean);
        if (values.length < (q.minSelections ?? (q.required === false ? 0 : 1))) { setError(q.question); return; }
        if (values.length) answers[q.id] = q.multiSelect ? values : values[values.length - 1];
      }
      void perform(() => answerDelegation(job, request.requestId, answers));
    }}>
      {request.questions.map(q => <Question q={q} key={q.id} />)}
      <Button type="submit" size="sm" variant="primary" disabled={busy}>{t('tools.codingAgent.answer')}</Button>
    </form>)}
    {!active && <details><summary>{t('tools.codingAgent.original')}</summary><p>{job.result || job.error || t('tools.codingAgent.noChanges')}</p></details>}
    {error && <p role="alert">{error}</p>}
    <div className="delegation-actions">
      {!active && job.thread_id && onContinue && <Button type="button" size="sm" onClick={() => onContinue(job)}>{t('tools.codingAgent.continueTask')}</Button>}
      {(job.link || waiting) && <Button type="button" size="sm" variant={job.status === 'needs_approval' ? 'primary' : 'secondary'} icon={<ExternalLink size={14} />} onClick={() => window.open(job.link || 'http://127.0.0.1:3773', '_blank', 'noopener,noreferrer')}>{t(job.status === 'needs_approval' ? 'tools.codingAgent.review' : 'tools.codingAgent.runtimeOpen')}</Button>}
      {active && <Button type="button" size="sm" variant="ghost" icon={<Square size={12} />} disabled={busy || ['starting','stopping','interrupt_requested'].includes(job.status)} onClick={() => {
        if (window.confirm(t('tools.codingAgent.threadStopConfirm', { title: job.title }))) void perform(() => stopDelegation(job));
      }}>{t('tools.codingAgent.threadStop')}</Button>}
    </div>
  </section>;
}
