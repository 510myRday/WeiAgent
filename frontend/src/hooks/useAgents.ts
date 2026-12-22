import { useState, useCallback, useEffect, useRef } from 'react';
import type {
  Agent,
  AgentProfile,
  CreateAgentPayload,
  UpdateAgentPayload,
  UpdateAgentWorkspacePayload,
} from '../types';
import {
  listAgents,
  createAgent,
  updateAgent,
  deleteAgent,
  updateAgentProfile,
} from '../api';
import { readPersistedActiveAgentId, writePersistedActiveAgentId } from '../utils/navigationState';
import { readWorkspaceRoute } from './useWorkspaceHistory';

export function useAgents() {
  const [agents, setAgents] = useState<Agent[]>([]);
  const [initialRoute] = useState(readWorkspaceRoute);
  const [activeAgentId, setActiveAgentId] = useState(() => initialRoute.agentId ?? readPersistedActiveAgentId());
  const [isLoadingAgents, setIsLoadingAgents] = useState(true);
  const hasLoadedRef = useRef(false);

  useEffect(() => {
    writePersistedActiveAgentId(activeAgentId);
  }, [activeAgentId]);

  const refreshAgents = useCallback(async () => {
    setIsLoadingAgents(true);
    try {
      const next = await listAgents();
      const keepEmpty = hasLoadedRef.current || (initialRoute.nav === 'agents' && initialRoute.agentId === '');
      setAgents(next);
      setActiveAgentId((current) => {
        if (!current && keepEmpty) return '';
        return next.some((agent) => agent.id === current) ? current : next[0]?.id ?? '';
      });
      hasLoadedRef.current = true;
      return next;
    } finally {
      setIsLoadingAgents(false);
    }
  }, [initialRoute]);

  const addAgent = useCallback(async (payload: CreateAgentPayload) => {
    const created = await createAgent(payload);
    setAgents((current) => [...current, created]);
    setActiveAgentId(created.id);
    return created;
  }, []);

  const editAgent = useCallback(async (id: string, payload: UpdateAgentPayload) => {
    const updated = await updateAgent(id, payload);
    setAgents((current) =>
      current.map((a) => (a.id === updated.id ? updated : a)),
    );
    return updated;
  }, []);

  const editAgentProfile = useCallback(async (
    id: string,
    agent: UpdateAgentPayload,
    workspace: UpdateAgentWorkspacePayload,
  ): Promise<AgentProfile> => {
    const updated = await updateAgentProfile(id, { agent, workspace });
    setAgents((current) =>
      current.map((item) => (item.id === updated.agent.id ? updated.agent : item)),
    );
    return updated;
  }, []);

  const removeAgent = useCallback(async (id: string) => {
    await deleteAgent(id);
    setAgents((current) => {
      const next = current.filter((a) => a.id !== id);
      setActiveAgentId((active) => active === id ? next[0]?.id ?? '' : active);
      return next;
    });
  }, []);

  return {
    agents,
    activeAgentId,
    setActiveAgentId,
    isLoadingAgents,
    refreshAgents,
    addAgent,
    editAgent,
    editAgentProfile,
    removeAgent,
  };
}
