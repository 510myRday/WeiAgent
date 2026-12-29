import { useEffect, useRef, useState } from 'react';
import { Pencil, NotebookPen, Save, Trash2 } from 'lucide-react';
import { deleteQuickNote, readQuickNote, saveQuickNote } from '../../api';
import { Button, Dialog, FormField, useFeedback } from '../../components/ui';
import { useBeforeUnloadGuard } from '../../hooks/useBeforeUnloadGuard';
import { useI18n } from '../../i18n';
import type { QuickNote, MemoGroup } from '../../types';
import { HtmlPreviewProvider } from '../chat/HtmlPreviewProvider';
import { MarkdownDocument } from '../chat/MarkdownContent';
import { MemoBadge } from './MemoFilters';

interface QuickNoteDialogProps {
  id?: string;
  groups: MemoGroup[];
  defaultGroup?: string;
  onClose: () => void;
  onChanged: (created: boolean, destination?: string) => void;
}

export function QuickNoteDialog({ id, onClose, onChanged, groups, defaultGroup }: QuickNoteDialogProps) {
  const { t, locale } = useI18n();
  const { confirm, toast } = useFeedback();
  const [note, setNote] = useState<QuickNote>();
  const [editing, setEditing] = useState(!id);
  const [title, setTitle] = useState('');
  const [content, setContent] = useState('');
  const [group, setGroup] = useState(defaultGroup ?? '');
  const [reload, setReload] = useState(0);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const body = useRef<HTMLTextAreaElement>(null);
  const dirty = editing && (group !== (note ? note.group_id ?? '' : defaultGroup ?? '') || title !== (note?.title ?? '') || content !== (note?.content ?? ''));
  const valid = Boolean(title.trim() || content.trim());
  useBeforeUnloadGuard(dirty || busy);

  useEffect(() => {
    if (!id) return;
    let stale = false;
    setError('');
    readQuickNote(id).then(value => {
      if (!stale) setNote(value);
    }).catch(() => {
      if (!stale) setError(t('quickNotes.loadFailed'));
    });
    return () => { stale = true; };
  }, [id, reload, t]);

  useEffect(() => { if (editing) body.current?.focus(); }, [editing]);

  async function close() {
    if (lock.current) return;
    if (dirty && !await confirm({ title: t('tasks.discard'), message: t('quickNotes.discard'), confirmLabel: t('tasks.discard') })) return;
    onClose();
  }

  async function submit(remove = false) {
    if (lock.current || (!remove && (!valid || !dirty))) return;
    if (remove && (!note || !await confirm({
      title: t('quickNotes.delete'), message: t('quickNotes.deleteHint'),
      confirmLabel: t('common.delete'), tone: 'danger',
    }))) return;
    lock.current = true;
    setBusy(true);
    setError('');
    try {
      if (remove && note) await deleteQuickNote(note);
      else await saveQuickNote({ title: title.trim(), content, group_id: group || null }, note);
      toast.success(t(remove ? 'quickNotes.deleted' : 'quickNotes.saved'));
      onChanged(!id, remove ? undefined : group || 'ungrouped');
    } catch (cause) {
      setError(t(cause instanceof Error && cause.message.startsWith('conflict:') ? 'quickNotes.conflict'
        : remove ? 'quickNotes.deleteFailed' : 'quickNotes.saveFailed'));
    } finally {
      lock.current = false;
      setBusy(false);
    }
  }

  function handleKey(event: React.KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>) {
    if (event.key !== 'Enter' || event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.ctrlKey || event.metaKey) {
      event.preventDefault();
      void submit();
    } else if (event.currentTarget !== body.current) body.current?.focus();
  }

  const updated = note && new Intl.DateTimeFormat(locale === 'zh' ? 'zh-CN' : 'en-US', {
    dateStyle: 'medium', timeStyle: 'short',
  }).format(new Date(note.updated_at));
  const reading = note && !editing;
  const heading = reading ? (
    <span className="memo-reader-heading">
      <span>{note.title || t('quickNotes.title')}</span>
      <MemoBadge id={note.group_id} name={groups.find(item => item.id === note.group_id)?.name} />
    </span>
  ) : t(!id ? 'quickNotes.new' : editing ? 'quickNotes.edit' : 'quickNotes.title');
  return <Dialog open size="lg" className="quick-note-dialog" busy={busy} onClose={() => void close()}
    closeLabel={t('common.close')} icon={<NotebookPen size={19} />}
    title={heading} bodyClassName={reading ? 'memo-reader-body' : undefined}
    description={updated && t('quickNotes.updated', { time: updated })}
    headerActions={editing && (
      <Button variant="primary" icon={<Save size={16} />} title={t('quickNotes.shortcut')}
        disabled={busy || !dirty || !valid} onClick={() => void submit()}>
        {t(busy ? 'common.saving' : 'common.save')}
      </Button>
    )}
    footer={reading && <>
      <Button className="quick-note-delete" variant="danger" icon={<Trash2 size={16} />} disabled={busy}
        onClick={() => void submit(true)}>{t('common.delete')}</Button>
      <Button variant="primary" icon={<Pencil size={16} />} disabled={busy} onClick={() => {
        setGroup(note.group_id ?? ''); setTitle(note.title); setContent(note.content); setEditing(true); setError('');
      }}>{t('quickNotes.editAction')}</Button>
    </>}>
    {editing ? <div className="quick-note-editor">
      <FormField label={t('quickNotes.subject')}>
        <input type="text" value={title} disabled={busy} placeholder={t('quickNotes.subjectPlaceholder')}
          onChange={event => setTitle(event.target.value)} onKeyDown={handleKey} />
      </FormField>
      <FormField label={t('quickNotes.group')}>
        <select value={group} disabled={busy} onChange={event => setGroup(event.target.value)}>
          <option value="">{t('quickNotes.ungrouped')}</option>
          {groups.map(item => <option key={item.id} value={item.id}>{item.name}</option>)}
        </select>
      </FormField>
      <FormField className="quick-note-content" label={t('quickNotes.content')}
        action={<span className="memo-format">Markdown</span>}>
        <textarea ref={body} onKeyDown={handleKey} value={content} disabled={busy}
          placeholder={t('quickNotes.placeholder')} onChange={event => setContent(event.target.value)} />
      </FormField>
    </div> : note ? (
      note.content.trim() && (
        <article className="quick-note-reader message-markdown">
          <HtmlPreviewProvider>
            <MarkdownDocument content={note.content} />
          </HtmlPreviewProvider>
        </article>
      )
    ) : !error && <p role="status">{t('sidebar.loading')}</p>}
    {error && <div className="page-recovery" role="alert">
      <span>{error}</span>{!editing && !note && <Button onClick={() => setReload(n => n + 1)}>{t('common.retry')}</Button>}
    </div>}
  </Dialog>;
}
