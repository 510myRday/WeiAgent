import { useCallback, useRef, useState } from 'react';
import type { Conversation } from '../types';

export type ActivitySnapshot = Map<string, Conversation[]>;

function latestTimestamp(conversations: Conversation[]) {
  let latest = '';
  let time = -Infinity;
  for (const { updated_at } of conversations) {
    const timestamp = Date.parse(updated_at);
    if (timestamp > time) {
      latest = updated_at;
      time = timestamp;
    }
  }
  return latest;
}

export function useAgentActivity(agentIds: string[]) {
  const [activity, setActivity] = useState<Record<string, string>>({});
  const [readyKey, setReadyKey] = useState('');
  const localActivity = useRef(new Map<string, string>());
  const key = agentIds.join('\n');

  // Reuse the workspace unread snapshot for agent ordering. Failed
  // scopes are absent from the snapshot and retain their previous timestamp.
  const applySnapshot = useCallback((snapshot: ActivitySnapshot) => {
    const updates = new Map<string, string>();
    for (const id of agentIds) {
      const conversations = snapshot.get(id);
      if (!conversations) continue;
      const latest = latestTimestamp(conversations);
      const local = localActivity.current.get(id);
      if (local && (!latest || Date.parse(local) > Date.parse(latest))) continue;
      localActivity.current.delete(id);
      updates.set(id, latest);
    }
    const ids = new Set(agentIds);
    for (const id of localActivity.current.keys()) {
      if (!ids.has(id)) localActivity.current.delete(id);
    }
    setActivity((current) => {
      const next: Record<string, string> = {};
      let changed = false;
      for (const id of agentIds) {
        const timestamp = updates.get(id) ?? current[id];
        if (timestamp) next[id] = timestamp;
        if (next[id] !== current[id]) changed = true;
      }
      return changed || Object.keys(next).length !== Object.keys(current).length ? next : current;
    });
    setReadyKey(key);
  }, [agentIds, key]);

  const touchAgentActivity = useCallback((agentId: string, updatedAt = new Date().toISOString()) => {
    if (!agentId || agentId.startsWith('group:')) return;
    localActivity.current.set(agentId, updatedAt);
    setActivity((current) => {
      const previous = current[agentId];
      if (previous && Date.parse(previous) >= Date.parse(updatedAt)) return current;
      return { ...current, [agentId]: updatedAt };
    });
  }, []);

  return { latestConversationUpdatedAtByAgent: activity, isReady: readyKey === key, applySnapshot, touchAgentActivity };
}
