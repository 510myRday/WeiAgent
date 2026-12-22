import { useEffect, useReducer, useRef, useState } from 'react';
import { listConversations, readActiveConversationRun, readGroupTasks } from '../../api';
import type { useConversations } from '../../hooks/useConversations';
import { pollWhileVisible } from '../../hooks/usePolling';
import type { Conversation, GroupDispatch } from '../../types';

type GroupSyncOptions = Pick<ReturnType<typeof useConversations>, 'isSending' | 'isLoadingChat' | 'loadMessages' | 'resumeActiveRun'> & {
  conversation?: Conversation;
  scopeId: string;
  visible: boolean;
};

function transcriptVersion(conversation: Conversation) {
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
  const previous = useRef({ id: '', version: '', tasks: '[]', statuses: new Map<string, string>() });

  useEffect(() => {
    if (previous.current.id === id) return;
    previous.current = { id, version: conversation ? transcriptVersion(conversation) : '', tasks: '[]', statuses: new Map() };
    setGroupTasks([]);
    setInspectedTask(null);
  }, [conversation, id]);

  useEffect(() => {
    if (!id || !visible) return;
    let disposed = false;
    const state = previous.current;
    const stop = pollWhileVisible(async () => {
      try {
        const tasks = await readGroupTasks(id);
        if (disposed) return;
        const snapshot = JSON.stringify(tasks);
        let finished = false;
        if (snapshot !== state.tasks) {
          finished = tasks.some(({ id, status }) => state.statuses.has(id)
            && state.statuses.get(id) !== status && (status === 'done' || status === 'cancelled'));
          state.tasks = snapshot;
          state.statuses = new Map(tasks.map((task) => [task.id, task.status]));
          setGroupTasks(tasks);
          setInspectedTask((current) => current ? tasks.find((task) => task.id === current.id) ?? null : null);
        }
        if (busy.current) return;

        // Other clients may start a turn or finish one between polls.
        const run = await readActiveConversationRun(id);
        if (disposed || busy.current) return;
        if (run?.status === 'running') {
          void resumeActiveRun(id, scopeId, run).catch((error) => console.warn('Group stream reconnect failed', error));
          return;
        }
        const latest = (await listConversations(scopeId)).find((item) => item.id === id);
        if (disposed || busy.current || !latest) return;
        const version = transcriptVersion(latest);
        if (finished || version !== state.version) {
          const loaded = await loadMessages(id, true);
          if (loaded && !disposed) state.version = version;
        }
      } catch (error) {
        if (!disposed) console.warn('Group status refresh failed', error);
      }
    }, 1000);
    return () => { disposed = true; stop(); };
  }, [id, scopeId, visible, revision, loadMessages, resumeActiveRun]);

  return { groupTasks, inspectedTask, setInspectedTask, refreshGroupTasks };
}
