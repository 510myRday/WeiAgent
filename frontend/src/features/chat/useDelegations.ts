import { useEffect, useState } from 'react';
import { pollWhileVisible } from '../../hooks/usePolling';
import type { CodingDelegation } from '../../toolTypes';

export function useDelegations(id: string | undefined, visible: boolean, trigger = '', sending = false) {
  const [jobs, setJobs] = useState<CodingDelegation[]>([]);
  const [error, setError] = useState('');
  useEffect(() => {
    setJobs([]);
    setError('');
  }, [id]);
  useEffect(() => {
    if (!visible) return;
    let disposed = false;
    const stop = pollWhileVisible(async () => {
      try {
        const { readDelegations } = await import('../../api/codingAgent');
        const next = await readDelegations(id);
        if (disposed) return;
        setError('');
        setJobs(old => next.length === old.length && next.every((j, i) => j.id === old[i].id && j.revision === old[i].revision) ? old : next);
        // The next tool call reactivates polling even after a long-idle conversation.
        if (id && !sending && next.every(j => j.notified)) stop();
      } catch (cause) {
        if (!disposed) setError(String(cause));
      }
    }, 3000);
    return () => { disposed = true; stop(); };
  }, [id, visible, trigger, sending]);
  return { jobs: id ? jobs.filter(j => j.conversation_id === id) : jobs, error,
    update: (job: CodingDelegation) => setJobs(list => list.map(j => j.id === job.id ? job : j)) };
}
