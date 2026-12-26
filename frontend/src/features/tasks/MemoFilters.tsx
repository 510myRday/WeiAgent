import { useState, type KeyboardEventHandler } from 'react';
import { Files, GripVertical, Inbox, Tag, Trash2 } from 'lucide-react';
import type { MemoGroup, MemoGroups } from '../../types';
import { deleteMemoGroup, saveMemoGroup } from '../../api';
import { Button, Dialog, FormField, useFeedback } from '../../components/ui';
import { useI18n } from '../../i18n';
import { useMemoGroupSort } from './useMemoGroupSort';

function memoTone(id: string) {
  return id ? ['iris', 'jade', 'amber', 'rose', 'blue'][id.charCodeAt(0) % 5] : 'neutral';
}

export function MemoBadge({ id, name }: { id: string | null; name?: string }) {
  const { t } = useI18n();
  const label = id ? name ?? '…' : t('quickNotes.ungrouped');
  return <span className="memo-tag" data-tone={memoTone(id ?? '')} title={label}>
    <Tag size={12} /><span className="memo-name">{label}</span>
  </span>;
}

export function MemoFilters({ catalog, filter, hidden, onKeyDown, onSelect, onOrder, savingOrder }: {
  catalog: MemoGroups; filter: string; hidden: boolean;
  onOrder: (groups: MemoGroup[]) => void; savingOrder: boolean;
  onKeyDown: KeyboardEventHandler<HTMLButtonElement>; onSelect: (id: string) => void;
}) {
  const { t } = useI18n();
  const sort = useMemoGroupSort(catalog.groups, onOrder);
  const total = catalog.groups.reduce((count, group) => count + group.count, catalog.ungrouped);
  const fixed = [
    { id: '', name: t('quickNotes.all'), count: total, Icon: Files },
    { id: 'ungrouped', name: t('quickNotes.ungrouped'), count: catalog.ungrouped, Icon: Inbox },
  ];
  const sortable = catalog.groups.length > 1;
  return <div id="task-filters-notes" className="task-subfilters memo-filters" role="group"
    aria-labelledby="task-category-notes" hidden={hidden}>
    {!hidden && fixed.map(({ id, name, count, Icon }) => (
      <button type="button" key={id} aria-pressed={id === filter} aria-label={name}
        onKeyDown={onKeyDown} onClick={() => onSelect(id)}>
        <Icon size={15} />
        <span className="memo-name" title={name}>{name}</span>
        <span className="task-category-count">{count}</span>
      </button>
    ))}
    {!hidden && catalog.groups.map(({ id, name, count }, index) => (
      <button type="button" key={id} aria-pressed={id === filter} aria-label={name}
        className={sortable ? 'memo-sortable' : undefined}
        aria-keyshortcuts={sortable ? 'Alt+ArrowUp Alt+ArrowDown' : undefined}
        data-dragging={sort.preview?.from === index || undefined}
        style={{ transform: sort.offset(index) }}
        onPointerDown={event => {
          sort.dragged.current = false;
          if (sortable && !savingOrder) sort.start(event, index);
        }}
        onPointerMove={sort.update} onPointerUp={sort.finish} onLostPointerCapture={sort.cancel}
        onKeyDown={event => {
          if (sortable && !savingOrder) sort.keyDown(event, index);
          if (!event.defaultPrevented) onKeyDown(event);
        }}
        onClick={event => { if (!event.detail || !sort.dragged.current) onSelect(id); }}>
        {sortable && <span className="memo-grip" title={t('quickNotes.reorder')}><GripVertical size={14} /></span>}
        <Tag size={15} data-tone={memoTone(id)} />
        <span className="memo-name" title={name}>{name}</span>
        <span className="task-category-count">{count}</span>
      </button>
    ))}
  </div>;
}

export function MemoGroupDialog({ group, onClose, onSaved }: {
  group?: MemoGroup; onClose: () => void; onSaved: (id: string) => void;
}) {
  const { t } = useI18n();
  const { confirm } = useFeedback();
  const [name, setName] = useState(group?.name ?? '');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  const valid = name.trim() && name.trim() !== group?.name;

  async function submit(remove = false) {
    if (busy || (!remove && !valid)) return;
    if (remove && !await confirm({ tone: 'danger', title: t('quickNotes.deleteGroup'),
      message: t('quickNotes.deleteGroupHint', { name: group?.name ?? '' }), confirmLabel: t('common.delete') })) return;
    setBusy(true);
    try {
      if (remove && group) {
        await deleteMemoGroup(group.id);
        onSaved('ungrouped');
      } else {
        const saved = await saveMemoGroup(name.trim(), group?.id);
        onSaved(saved.id);
      }
    } catch (cause) {
      setError(t(cause instanceof Error && cause.message.startsWith('conflict:') ? 'quickNotes.duplicate' : 'quickNotes.groupError'));
      setBusy(false);
    }
  }

  return <Dialog open busy={busy} size="sm" icon={<Tag size={18} />} closeLabel={t('common.close')} onClose={onClose}
    title={t(group ? 'quickNotes.editGroup' : 'quickNotes.newGroup')}
    footer={<>
      {group && <Button className="memo-remove" variant="danger" disabled={busy} icon={<Trash2 size={15} />}
        onClick={() => void submit(true)}>{t('quickNotes.deleteGroup')}</Button>}
      <Button disabled={busy} onClick={onClose}>{t('common.cancel')}</Button>
      <Button variant="primary" disabled={!valid || busy} onClick={() => void submit()}>{t('common.save')}</Button>
    </>}>
    <FormField label={t('quickNotes.groupName')}>
      <input value={name} maxLength={60} onChange={event => { setName(event.target.value); setError(''); }}
        onKeyDown={event => {
          if (event.key === 'Enter' && !event.nativeEvent.isComposing && event.keyCode !== 229) void submit();
        }} />
    </FormField>
    {error && <p role="alert" className="error-text">{error}</p>}
  </Dialog>;
}
