import { useEffect, useReducer, useRef, useState } from 'react';
import { readGroupSync, readGroupTasks } from '../../api';
import type { useConversations } from '../../hooks/useConversations';
import { pollWhileVisible } from '../../hooks/usePolling';
import type { Conversation, GroupDispatch } from '../../types';

type GroupSyncOptions = Pick<ReturnType<typeof useConversations>, 'isSending' | 'isLoadingChat' | 'loadMessages' | 'resumeActiveRun'> & {
  conversation?: Conversation;
  scopeId: string;
  visible: boolean;
};

function transcriptVersion(conversation: Pick<Conversation, 'updated_at' | 'message_count'>) {
  return `${conversation.updated_at}:${conversation.message_count}`;
}

/** One writer for task updates, including after a cancel/stop request. */
export function useGroupSync({ conversation, scopeId, visible, isSending, isLoadingChat, loadMessages, resumeActiveRun }: GroupSyncOptions) {
  const id = conversation?.id ?? '';
  const [groupTasks, setGroupTasks] = useState<GroupDispatch[]>([]);
  const [inspectedTask, setInspectedTask] = useState<GroupDispatch | null>(null);
  const [revision, refreshGroupTasks] = useReducer((n) => n + 1, 0);
  const busy = useRef(false);
  busy.current = isSending || isLoadingChat;
  const previous = useRef({ id: '', version: '', statuses: new Map<string, string>() });

  useEffect(() => {
    if (previous.current.id === id) return;
    previous.current = { id, version: conversation ? transcriptVersion(conversation) : '', statuses: new Map() };
    setGroupTasks([]);
    setInspectedTask(null);
  }, [conversation, id]);

  useEffect(() => {
    if (!id || !visible) return;
    let disposed = false;
    const state = previous.current;
    let tasksRevision: string | undefined;
    let liveTasks = false;
    let needsRefresh = false;
    const stop = pollWhileVisible(async () => {
      try {
        const latest = await readGroupSync(id);
        if (disposed) return;
        // In-memory phases can change without writing a dispatch. Only live
        // tasks need phase refreshes when the database revision is unchanged.
        if (latest.revision !== tasksRevision || liveTasks) {
          const tasks = await readGroupTasks(id);
          if (disposed) return;
          needsRefresh ||= tasks.some(({ id, status }) => state.statuses.has(id)
            && state.statuses.get(id) !== status && (status === 'done' || status === 'cancelled'));
          liveTasks = tasks.some(({ status }) => status === 'running' || status === 'processing');
          tasksRevision = latest.revision;
          state.statuses = new Map(tasks.map((task) => [task.id, task.status]));
          setGroupTasks(tasks);
          setInspectedTask((current) => current ? tasks.find((task) => task.id === current.id) ?? null : null);
        }
        if (busy.current) return;

        const run = latest.run;
        if (run?.status === 'running') {
          void resumeActiveRun(id, scopeId, run).catch((error) => console.warn('Group stream reconnect failed', error));
          return;
        }
        const version = transcriptVersion(latest);
        if (needsRefresh || version !== state.version) {
          const loaded = await loadMessages(id, true);
          if (loaded && !disposed) {
            state.version = version;
            needsRefresh = false;
          }
        }
      } catch (error) {
        if (!disposed) console.warn('Group status refresh failed', error);
      }
    }, 1000);
    return () => { disposed = true; stop(); };
  }, [id, scopeId, visible, revision, loadMessages, resumeActiveRun]);

  return { groupTasks, inspectedTask, setInspectedTask, refreshGroupTasks };
}
