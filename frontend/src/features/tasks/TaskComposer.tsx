import { useEffect, useRef, useState } from 'react';
import { Plus } from 'lucide-react';
import { Button } from '../../components/ui';
import { useI18n } from '../../i18n';
import { useSessionState, writeSessionValue } from '../../hooks/useSessionState';
import { TASK_TITLE_LIMIT } from './taskPresentation';

export function TaskComposer({ onCreate }: { onCreate: (title: string) => Promise<boolean> }) {
  const { t } = useI18n();
  const [title, setTitle] = useSessionState('task-quick-title', '');
  const [creating, setCreating] = useState(false);
  const locked = useRef(false);
  const input = useRef<HTMLInputElement>(null);
  const restoreFocus = useRef(false);
  useEffect(() => {
    if (!creating && restoreFocus.current) { input.current?.focus(); restoreFocus.current = false; }
  }, [creating]);

  async function submit() {
    if (locked.current || !title.trim()) return;
    locked.current = true;
    setCreating(true);
    try {
      if (await onCreate(title.trim())) { writeSessionValue('task-quick-title', ''); setTitle(''); }
    } finally {
      locked.current = false;
      restoreFocus.current = true;
      setCreating(false);
    }
  }

  return (
    <form className="task-composer" aria-label={t('tasks.add')} onSubmit={(event) => { event.preventDefault(); void submit(); }}>
      <input
        ref={input}
        value={title}
        maxLength={TASK_TITLE_LIMIT}
        placeholder={t('tasks.quickAddPlaceholder')}
        aria-label={t('tasks.quickAddPlaceholder')}
        disabled={creating}
        onChange={(event) => setTitle(event.target.value)}
        onKeyDown={(event) => { if (event.key === 'Enter' && (event.nativeEvent.isComposing || event.keyCode === 229)) event.preventDefault(); }}
      />
      <Button type="submit" variant="primary" icon={<Plus size={16} />} disabled={!title.trim() || creating}>
        {creating ? t('common.saving') : t('tasks.add')}
      </Button>
    </form>
  );
}
