import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AGENT_SKILLS_CONFIG_CHANGED_EVENT, AGENT_TOOLS_CONFIG_CHANGED_EVENT,
  readAgentMcpConfig, readAgentSkillsConfig, readAgentToolsConfig, updateAgentToolsConfig,
} from '../../api';
import { useFeedback } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { AgentToolsSettings, McpServer, SkillSettings } from '../../toolTypes';
import { userErrorMessage } from '../../utils/userError';
import type { ComposerShortcutItem } from './ChatComposer';

export function useChatTools(agentId: string, group: boolean) {
  const { t } = useI18n();
  const { confirm, toast } = useFeedback();
  const [mcpServers, setMcpServers] = useState<McpServer[]>([]);
  const [skills, setSkills] = useState<SkillSettings | null>(null);
  const [agentTools, setAgentTools] = useState<AgentToolsSettings | null>(null);
  const [isSavingTerminalPermission, setSaving] = useState(false);
  const generation = useRef(0);

  useEffect(() => {
    const lifecycle = generation;
    const version = ++lifecycle.current;
    const current = () => version === generation.current;
    let skillRequest = 0;
    let toolRequest = 0;
    setMcpServers([]);
    setSkills(null);
    setAgentTools(null);
    setSaving(false);
    if (!agentId) return;

    async function loadSkills() {
      const request = ++skillRequest;
      const value = await readAgentSkillsConfig(agentId);
      if (current() && request === skillRequest) setSkills(value);
    }

    async function loadTools(initial = false) {
      const request = ++toolRequest;
      const settings = await readAgentToolsConfig(agentId);
      if (!current() || request !== toolRequest) return;
      const { terminal } = settings.overrides;
      // Migrate older agent overrides once, never on a group coordinator's behalf.
      if (!initial || group || terminal.permission_mode === undefined || terminal.enabled !== undefined) {
        setAgentTools(settings);
        return;
      }
      const overrides = {
        ...settings.overrides,
        terminal: { ...terminal, enabled: settings.effective.terminal.enabled },
      };
      setAgentTools({ ...settings, overrides });
      try {
        const saved = await updateAgentToolsConfig(agentId, overrides);
        if (current() && request === toolRequest) setAgentTools(saved);
      } catch (error) {
        if (current()) toast.error(userErrorMessage(error, {
          summary: t('tools.terminal.saveFailed'), recovery: t('error.retryConnection'),
        }));
      }
    }

    // Independent reads: a slow MCP lookup must not delay the permission UI.
    void readAgentMcpConfig(agentId).then((mcp) => {
      if (current()) setMcpServers(mcp.effective);
    }).catch(() => undefined);
    void loadSkills().catch(() => undefined);
    void loadTools(true).catch(() => undefined);
    function onConfigChange(event: Event) {
      if ((event as CustomEvent<{ agentId?: string }>).detail?.agentId !== agentId) return;
      const refresh = event.type === AGENT_SKILLS_CONFIG_CHANGED_EVENT ? loadSkills : loadTools;
      void refresh().catch(() => undefined);
    }
    window.addEventListener(AGENT_SKILLS_CONFIG_CHANGED_EVENT, onConfigChange);
    window.addEventListener(AGENT_TOOLS_CONFIG_CHANGED_EVENT, onConfigChange);
    return () => {
      ++lifecycle.current;
      window.removeEventListener(AGENT_SKILLS_CONFIG_CHANGED_EVENT, onConfigChange);
      window.removeEventListener(AGENT_TOOLS_CONFIG_CHANGED_EVENT, onConfigChange);
    };
  }, [agentId, group, t, toast]);

  const shortcutItems = useMemo(() => {
    const items: ComposerShortcutItem[] = [];
    for (const server of mcpServers) {
      if (server.enabled) items.push({ kind: 'mcp', id: server.id, name: server.name, label: server.name });
    }
    for (const skill of skills?.effective ?? []) {
      if (skill.enabled) items.push({ kind: 'skill', id: skill.name, name: skill.name, label: skill.name });
    }
    if (agentTools?.effective.coding_agent?.enabled && agentTools.effective.coding_agent.mcp_server_id) {
      const label = t('tools.codingAgent.delegate');
      items.unshift({ kind: 'builtin_tool', id: 't3_code_delegate', name: label, label });
    }
    if (agentTools?.effective.web_search.enabled) {
      const label = t('tools.webSearch.name');
      items.push({ kind: 'builtin_tool', id: 'web_search', name: label, label });
    }
    return items;
  }, [skills, agentTools, mcpServers, t]);

  async function handleTerminalPermissionModeChange(mode: 'request_approval' | 'full_access') {
    if (!agentId || !agentTools || isSavingTerminalPermission) return;
    if (agentTools.effective.terminal.permission_mode === mode) return;
    const version = generation.current;
    if (mode === 'full_access') {
      const confirmed = await confirm({
        title: t('tools.terminal.fullAccessTitle'),
        message: t('tools.terminal.fullAccessConfirm'),
        confirmLabel: t('tools.terminal.fullAccess'),
        tone: 'warning',
      });
      if (!confirmed || version !== generation.current) return;
    }

    const overrides = {
      ...agentTools.overrides,
      terminal: {
        ...agentTools.overrides.terminal,
        enabled: agentTools.overrides.terminal.enabled ?? agentTools.effective.terminal.enabled,
        permission_mode: mode,
      },
    };
    setSaving(true);
    try {
      const saved = await updateAgentToolsConfig(agentId, overrides);
      if (version === generation.current) setAgentTools(saved);
    } catch (error) {
      if (version === generation.current) toast.error(userErrorMessage(error, {
        summary: t('tools.terminal.saveFailed'), recovery: t('error.retryConnection'),
      }));
    } finally {
      if (version === generation.current) setSaving(false);
    }
  }

  return { mcpServers, agentTools, shortcutItems, isSavingTerminalPermission, handleTerminalPermissionModeChange };
}
