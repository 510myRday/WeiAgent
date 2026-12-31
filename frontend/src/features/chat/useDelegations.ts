import { useEffect, useMemo, useState } from 'react';
import { pollWhileVisible } from '../../hooks/usePolling';
import type { CodingDelegation } from '../../toolTypes';
import type { UiMessageItem } from '../../types';

// message_id belongs to the user. A streamed reply can change its server ID
// as tool calls and text merge into the same bubble.
export function delegationsByReply(messages: UiMessageItem[], jobs: CodingDelegation[] = []) {
  const result = new Map<UiMessageItem, CodingDelegation[]>();
  if (!jobs.length) return result;
  const assistants = new Map<string, UiMessageItem>();
  const replies = new Map<string, UiMessageItem>();
  let userId = '';
  for (const item of messages) {
    if (item.role === 'user') {
      userId = item.id;
      continue;
    }
    if (item.role !== 'assistant' || item.system_event) continue;
    if (item.id) assistants.set(item.id, item);
    assistants.set(item.clientId, item);
    if (userId && !replies.has(userId)) replies.set(userId, item);
    for (const block of item.blocks ?? []) {
      if (block.type !== 'tool' || block.tool.name !== 't3_code_delegate') continue;
      if (block.tool.arguments.delegation_id) continue;
      if (userId) replies.set(userId, item);
      // The first page of history may start after the user message.
      const data = block.tool.result?.structured_content as { delegation_id?: string } | undefined;
      if (data?.delegation_id) replies.set(data.delegation_id, item);
    }
  }
  for (const job of jobs) {
    const notice = job.notified ? job.id : job.notice_id;
    const reply = (notice && assistants.get(notice)) || replies.get(job.id) || replies.get(job.message_id);
    if (reply) result.set(reply, [...(result.get(reply) ?? []), job]);
  }
  return result;
}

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
  const visibleJobs = useMemo(() => id ? jobs.filter(j => j.conversation_id === id) : jobs, [id, jobs]);
  return { jobs: visibleJobs, error,
    update: (job: CodingDelegation) => setJobs(list => list.map(j => j.id === job.id ? job : j)) };
}
