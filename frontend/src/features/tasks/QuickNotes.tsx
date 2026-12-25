import '../../styles/features/quickNotes.css';
import { useCallback, useEffect, useRef, useState } from 'react';
import { ListFilter, LoaderCircle, Plus, SearchX, StickyNote, X } from 'lucide-react';
import { listQuickNotes } from '../../api';
import { Button, EmptyState, IconButton, PaneHeader } from '../../components/ui';
import { useDebouncedValue } from '../../hooks/useDebouncedValue';
import { useI18n } from '../../i18n';
import type { QuickNote } from '../../types';
import { QuickNoteDialog } from './QuickNoteDialog';
import { formatTaskTime } from './taskPresentation';

const PAGE_SIZE = 24;

interface QuickNotesProps {
  search: string;
  onClearSearch: () => void;
  onBackToList: () => void;
  onChanged: () => void;
}

export function QuickNotes({ search, onClearSearch, onBackToList, onChanged }: QuickNotesProps) {
  const { t, locale } = useI18n();
  const query = useDebouncedValue(search.trim(), 200);
  const [selected, setSelected] = useState<string>();
  const [notes, setNotes] = useState<QuickNote[]>([]);
  const [loading, setLoading] = useState(true);
  const [more, setMore] = useState(false);
  const [failed, setFailed] = useState(false);
  const request = useRef(0);

  const load = useCallback(async (offset = 0) => {
    const version = ++request.current;
    setLoading(true);
    setFailed(false);
    if (!offset) { setNotes([]); setMore(false); }
    try {
      const page = await listQuickNotes(query, offset, PAGE_SIZE + 1);
      if (request.current !== version) return;
      setMore(page.length > PAGE_SIZE);
      setNotes(current => {
        const items = [...(offset ? current : []), ...page.slice(0, PAGE_SIZE)];
        return [...new Map(items.map(item => [item.id, item])).values()];
      });
    } catch {
      if (request.current === version) setFailed(true);
    } finally {
      if (request.current === version) setLoading(false);
    }
  }, [query]);

  useEffect(() => {
    void load();
    return () => { request.current += 1; };
  }, [load]);

  function changed(created: boolean) {
    setSelected(undefined);
    if (created && query) onClearSearch();
    else void load();
    onChanged();
  }

  return <section className="tasks-workspace quick-notes" aria-label={t('quickNotes.title')}>
    <div className="quick-notes-heading">
      <PaneHeader className="tasks-page-header" variant="page" title={t('quickNotes.title')}
        description={t('quickNotes.subtitle')} actions={<>
          <IconButton className="task-filter-button" variant="ghost" label={t('tasks.filters')} onClick={onBackToList}>
            <ListFilter size={18} />
          </IconButton>
          <Button className="task-create" variant="primary" icon={<Plus size={16} />} onClick={() => setSelected('new')}
            aria-label={t('quickNotes.new')} title={t('quickNotes.new')}>{t('quickNotes.new')}</Button>
        </>} />
      {search.trim() && <button className="task-active-search" type="button" onClick={onClearSearch}
        aria-label={t('workspace.clearSearch', { field: search.trim() })}>
        <span>{search.trim()}</span><X size={14} />
      </button>}
    </div>
    <div aria-busy={loading || query !== search.trim()}>
      {notes.length > 0 && <ul className="quick-note-grid">
        {notes.map(note => <li key={note.id}>
          <button type="button" className="quick-note-card" aria-haspopup="dialog"
            aria-label={t('quickNotes.open', { name: note.title || note.content.trim().slice(0, 60) })}
            onClick={() => setSelected(note.id)}>
            {note.title && <strong>{note.title}</strong>}
            {note.content && <span>{note.content}</span>}
            <time dateTime={note.updated_at}>{formatTaskTime(note.updated_at, locale)}</time>
          </button>
        </li>)}
      </ul>}
      {loading && !notes.length && <div className="task-list-loading" role="status">
        <LoaderCircle size={19} className="is-spinning" />{t('sidebar.loading')}
      </div>}
      {!loading && !failed && !notes.length && <EmptyState
        icon={query ? <SearchX size={26} /> : <StickyNote size={26} />}
        title={t(query ? 'quickNotes.noMatches' : 'quickNotes.empty')}
        description={query ? undefined : t('quickNotes.emptyHint')}
        action={query ? <Button onClick={onClearSearch}>{t('tasks.clearSearch')}</Button> : undefined} />}
      {failed ? <div className="page-recovery" role="alert">
        <span>{t('quickNotes.loadFailed')}</span><Button onClick={() => void load(notes.length)}>{t('common.retry')}</Button>
      </div> : more && <div className="task-list-more">
        <Button disabled={loading} onClick={() => void load(notes.length)}>{t('tasks.loadMore')}</Button>
      </div>}
    </div>
    {selected && <QuickNoteDialog key={selected} id={selected === 'new' ? undefined : selected}
      onClose={() => setSelected(undefined)} onChanged={changed} />}
  </section>;
}
