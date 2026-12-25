import { useState } from 'react';
import { CalendarClock, ChevronDown, CircleCheck, Ellipsis, MousePointerClick } from 'lucide-react';
import { useI18n } from '../../i18n';
import { Button, IconButton, useDismissiblePopover } from '../../components/ui';
import { Menu } from '../../components/ui/Menu';
import type { TaskKind } from '../../types';

export const kindIcons = { todo: CircleCheck, manual: MousePointerClick, scheduled: CalendarClock };

export function TaskKindMenu({ kind, onSelect, disabled, convert = false }: {
  kind: TaskKind;
  onSelect: (kind: TaskKind) => void;
  disabled?: boolean;
  convert?: boolean;
}) {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);
  const ref = useDismissiblePopover<HTMLDivElement>(open, close);
  const Icon = kindIcons[kind];
  const label = t(convert ? 'tasks.convert' : 'tasks.chooseKind');
  const props = { 'aria-haspopup': 'menu' as const, 'aria-expanded': open, disabled, onClick: () => setOpen(!open) };
  return <div ref={ref} className={convert ? 'task-kind-picker is-convert' : 'task-kind-picker'}
    onBlur={(event) => { if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) close(); }}>
    {convert ? <IconButton {...props} label={label}><Ellipsis size={17} /></IconButton> :
      <Button {...props} variant="ghost" aria-label={label} icon={<Icon size={16} />}>
        {t(`tasks.kind.${kind}`)} <ChevronDown size={14} />
      </Button>}
    {open && <Menu className="task-kind-menu" onClose={close} aria-label={label}>
      {(Object.keys(kindIcons) as TaskKind[]).filter((key) => !convert || key !== kind).map((key) => {
        const ItemIcon = kindIcons[key];
        return <button type="button" key={key} className={key === kind ? 'is-current' : ''}
          onClick={() => { close(); onSelect(key); }}>
          <ItemIcon size={18} />
          <span>{convert ? t('tasks.convertTo', { kind: t(`tasks.singular.${key}`) }) : t(`tasks.kind.${key}`)}
            <small>{t(`tasks.kindHint.${key}`)}</small>
          </span>
        </button>;
      })}
    </Menu>}
  </div>;
}
