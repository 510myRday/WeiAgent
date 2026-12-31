import { useState } from 'react';
import { useI18n } from '../../i18n';
import type { McpTool } from '../../toolTypes';

const functions = [
  {
    name: 't3_code_delegate',
    description: 'tools.codingAgent.delegateFunctionDesc',
    actions: ['auto', 'new', 'continue', 'list', 'search', 'read', 'status', 'steer', 'queue', 'wait', 'cancel', 'fork', 'archive'],
    params: ['action', 'task', 'thread', 'delegation_id', 'project', 'provider', 'model', 'model_options', 'runtime_mode', 'timeout_seconds', 'attachments', 'query', 'limit', 'cursor', 'view', 'item_id', 'text_offset', 'title'],
  },
  {
    name: 't3_code_config',
    description: 'tools.codingAgent.configFunctionDesc',
    actions: ['get', 'update', 'providers', 'models', 'projects', 'project_read', 'project_create', 'project_delete', 'worktrees', 'environment'],
    params: ['action', 'project', 'provider', 'model', 'model_options', 'runtime_mode', 'timeout_seconds', 'query', 'title', 'workspace_root', 'create_if_missing', 'force', 'thread', 'cursor', 'limit'],
  },
] as const;

// Classify the local integration only. These labels never grant permission to invoke an MCP tool.
const integrated = new Set([
  'orchestrator_capabilities', 't3_project_list', 't3_project_read', 't3_project_delete', 't3_environment_read',
  't3_thread_search', 't3_thread_interrupt', 't3_thread_wait', 't3_pending_request',
  't3_attachment_prepare_upload', 't3_attachment_discard', 't3_thread_send_attachments',
]);
const partial = new Set([
  't3_project_create', 't3_thread_launch', 't3_thread_send', 't3_thread_list', 't3_thread_read',
  't3_thread_transfer', 't3_thread_organize', 't3_worktree_list', 't3_queue',
]);
const levels = ['integrated', 'partial', 'unused'] as const;
function level(name: string) {
  return integrated.has(name) ? 'integrated' : partial.has(name) ? 'partial' : 'unused';
}

export function CodingAgentFunctions({ tools, enabled }: { tools: readonly Pick<McpTool, 'name'>[]; enabled: boolean }) {
  const { t } = useI18n();
  const [filter, setFilter] = useState<'all' | typeof levels[number]>('all');
  const labels = {
    all: t('tools.codingAgent.allTools'),
    integrated: t('tools.codingAgent.integrated'),
    partial: t('tools.codingAgent.partial'),
    unused: t('tools.codingAgent.unused'),
  };
  const groups = levels.map(key => ({ key, tools: tools.filter(tool => level(tool.name) === key) }));
  return <>
    <details className="coding-agent-tool-details">
      <summary>{t('tools.codingAgent.mcpToolList', { count: tools.length })}</summary>
      <p className="coding-function-note">{t('tools.codingAgent.internalToolsHint')}</p>
      {tools.length ? <>
        <div className="coding-tool-filters" role="group" aria-label={t('tools.codingAgent.integrationFilter')}>
          {[{ key: 'all' as const, tools }, ...groups].map(group => (
            <button key={group.key} type="button" aria-pressed={filter === group.key} onClick={() => setFilter(group.key)}>
              {labels[group.key]} <span>{group.tools.length}</span>
            </button>
          ))}
        </div>
        <ul className="coding-agent-tool-list" aria-label={t('tools.codingAgent.mcpToolList', { count: tools.length })}>
          {groups.filter(group => filter === 'all' || group.key === filter).flatMap(group => group.tools.map(tool => (
            <li key={tool.name}>
              <code>{tool.name}</code>
              <span className={`coding-integration is-${group.key}`}>{labels[group.key]}</span>
            </li>
          )))}
        </ul>
      </> : <p className="coding-function-note">{t('tools.codingAgent.noTools')}</p>}
    </details>
    <details className="coding-agent-function-details">
      <summary>{t('tools.codingAgent.functionDetailsTitle', { count: functions.length })}</summary>
      <p className="coding-function-note">{t(enabled ? 'tools.codingAgent.functionsHint' : 'tools.codingAgent.functionsDisabled')}</p>
      <div className="coding-agent-function-list">
        {functions.map(fn => (
          <div className="coding-agent-function-item" key={fn.name}>
            <code>{fn.name}</code>
            <p>{t(fn.description)}</p>
            <div className="coding-agent-function-params">
              {fn.actions.map(action => <code key={action} className="coding-agent-chip">{action}</code>)}
            </div>
            <details className="coding-function-arguments">
              <summary>{t('tools.codingAgent.parameters')}</summary>
              <code>{fn.params.join(', ')}</code>
            </details>
          </div>
        ))}
      </div>
    </details>
  </>;
}
