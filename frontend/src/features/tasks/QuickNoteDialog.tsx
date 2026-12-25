import { useEffect, useRef, useState } from 'react';
import { Pencil, StickyNote, Trash2 } from 'lucide-react';
import { deleteQuickNote, readQuickNote, saveQuickNote } from '../../api';
import { Button, Dialog, useFeedback } from '../../components/ui';
import { useBeforeUnloadGuard } from '../../hooks/useBeforeUnloadGuard';
import { useI18n } from '../../i18n';
import type { QuickNote } from '../../types';

interface QuickNoteDialogProps {
  id?: string;
  onClose: () => void;
  onChanged: (created: boolean) => void;
}

export function QuickNoteDialog({ id, onClose, onChanged }: QuickNoteDialogProps) {
  const { t, locale } = useI18n();
  const { confirm, toast } = useFeedback();
  const [note, setNote] = useState<QuickNote>();
  const [editing, setEditing] = useState(!id);
  const [title, setTitle] = useState('');
  const [content, setContent] = useState('');
  const [reload, setReload] = useState(0);
  const [error, setError] = useState('');
  const [busy, setBusy] = useState(false);
  const lock = useRef(false);
  const body = useRef<HTMLTextAreaElement>(null);
  const dirty = editing && (title !== (note?.title ?? '') || content !== (note?.content ?? ''));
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

  async function close(cancelEdit = false) {
    if (lock.current) return;
    if (dirty && !await confirm({ title: t('tasks.discard'), message: t('quickNotes.discard'), confirmLabel: t('tasks.discard') })) return;
    if (cancelEdit && note) {
      setEditing(false);
      setError('');
    } else onClose();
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
      else await saveQuickNote({ title: title.trim(), content }, note);
      toast.success(t(remove ? 'quickNotes.deleted' : 'quickNotes.saved'));
      onChanged(!id);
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
  return <Dialog open size="md" className="quick-note-dialog" busy={busy} onClose={() => void close()}
    closeLabel={t('common.close')} icon={<StickyNote size={19} />}
    title={t(!id ? 'quickNotes.new' : editing ? 'quickNotes.edit' : 'quickNotes.title')}
    description={updated && t('quickNotes.updated', { time: updated })}
    footer={editing ? <>
      <Button disabled={busy} onClick={() => void close(true)}>{t('common.cancel')}</Button>
      <Button variant="primary" disabled={busy || !dirty || !valid} onClick={() => void submit()}>
        {t(busy ? 'common.saving' : 'common.save')}
      </Button>
    </> : note && <>
      <Button className="quick-note-delete" variant="danger" icon={<Trash2 size={16} />} disabled={busy}
        onClick={() => void submit(true)}>{t('common.delete')}</Button>
      <Button variant="primary" icon={<Pencil size={16} />} disabled={busy} onClick={() => {
        setTitle(note.title); setContent(note.content); setEditing(true); setError('');
      }}>{t('quickNotes.editAction')}</Button>
    </>}>
    {editing ? <div className="quick-note-editor">
      <input type="text" maxLength={120} value={title} disabled={busy} aria-label={t('quickNotes.subject')}
        placeholder={t('quickNotes.subject')} onChange={event => setTitle(event.target.value)}
        onKeyDown={handleKey} />
      <textarea ref={body} onKeyDown={handleKey} value={content} maxLength={50000} disabled={busy} aria-label={t('quickNotes.content')}
        placeholder={t('quickNotes.placeholder')} onChange={event => setContent(event.target.value)} />
      <div className="quick-note-meta">
        <span>{t('quickNotes.shortcut')}</span><span>{content.length.toLocaleString()} / 50,000</span>
      </div>
    </div> : note ? <article className="quick-note-reader">
      {note.title && <h3>{note.title}</h3>}
      {note.content && <p>{note.content}</p>}
    </article> : !error && <p role="status">{t('sidebar.loading')}</p>}
    {error && <div className="page-recovery" role="alert">
      <span>{error}</span>{!editing && !note && <Button onClick={() => setReload(n => n + 1)}>{t('common.retry')}</Button>}
    </div>}
  </Dialog>;
}
