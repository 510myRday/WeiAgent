import { useI18n } from '../i18n';
import type { Agent, ChatGroup } from '../types';
import { executorValue, parseTaskExecutor } from '../utils/executor';
import { agentDisplayName } from './AgentListItem';

export function ExecutorOptions({ agents, groups, value, optionLabel = (name) => name, agentLabel, filtering }: {
  agents: Agent[];
  groups: ChatGroup[];
  value: string;
  optionLabel?: (name: string, id: string) => string;
  agentLabel?: string;
  filtering?: boolean;
}) {
  const { t } = useI18n();
  const executor = parseTaskExecutor(value);
  const unknownExecutor = executor
    ? executor.kind === 'group'
      ? !groups.some((group) => group.id === executor.id)
      : !agents.some((agent) => agent.id === executor.id)
    : false;
  return <>
    {unknownExecutor ? <option value={value}>{executor?.kind === 'group' ? t('tasks.unavailableGroup') : t('tasks.unavailableAgent')}</option> : null}
    {(!filtering || agents.length > 0) && <optgroup label={agentLabel ?? t('tasks.detail.executorGroups.agents')}>
      {agents.map((agent) => <option value={agent.id} key={`agent:${agent.id}`}>{optionLabel(agentDisplayName(agent, t), agent.id)}</option>)}
    </optgroup>}
    {(!filtering || groups.length > 0) && <optgroup label={t('tasks.detail.executorGroups.groups')}>
      {groups.length > 0
        ? groups.map((group) => <option value={executorValue(null, group.id)} key={`group:${group.id}`}>{optionLabel(group.name, group.id)}</option>)
        : <option value="__no_group_chats__" disabled>{t('tasks.detail.executorGroups.emptyGroups')}</option>}
    </optgroup>}
  </>;
}
