import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { readTaskPlans } from '../../api';
import { useFeedback } from '../../components/ui';
import { usePolling } from '../../hooks/usePolling';
import { useI18n } from '../../i18n';
import type { TaskPlan } from '../../toolTypes';
import type { UiMessageItem } from '../../types';
import { userErrorMessage } from '../../utils/userError';
import { getTaskPlanSyncKey } from './taskPlanSync';

export function useTaskPlans(conversationId: string, messages: UiMessageItem[], enabled: boolean, sending: boolean) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [plans, setPlans] = useState<TaskPlan[]>([]);
  const [loading, setLoading] = useState(false);
  const [open, setOpen] = useState(false);
  const version = useRef(0);
  const activeId = enabled ? conversationId : '';
  const syncKey = useMemo(() => activeId ? getTaskPlanSyncKey(messages) : '', [activeId, messages]);

  const refresh = useCallback(async (silent = false) => {
    if (!activeId) return;
    const request = ++version.current;
    if (!silent) setLoading(true);
    try {
      const next = await readTaskPlans(activeId);
      if (request === version.current) {
        setPlans((current) => JSON.stringify(current) === JSON.stringify(next) ? current : next);
      }
    } catch (error) {
      if (!silent && request === version.current) {
        toast.error(userErrorMessage(error, {
          summary: t('chat.taskPlanLoading'),
          recovery: t('error.retryConnection'),
        }));
      }
    } finally {
      if (request === version.current) setLoading(false);
    }
  }, [activeId, t, toast]);

  useEffect(() => {
    setPlans([]);
    setOpen(false);
  }, [conversationId]);

  const lastId = useRef('');
  useEffect(() => {
    const requests = version;
    const silent = lastId.current === activeId;
    lastId.current = activeId;
    if (!activeId) setLoading(false);
    else void refresh(silent);
    return () => { ++requests.current; };
  }, [activeId, refresh, syncKey]);
  usePolling(() => refresh(true), 1200, Boolean(activeId && sending), false);

  return { plans, loading, open, setOpen };
}
