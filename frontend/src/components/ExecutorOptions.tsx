import { useI18n } from '../i18n';
import type { Agent, ChatGroup } from '../types';
import { executorValue, parseTaskExecutor } from '../utils/executor';
import { agentDisplayName } from './AgentListItem';

export function ExecutorOptions({ agents, groups, value }: {
  agents: Agent[];
  groups: ChatGroup[];
  value: string;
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
    <optgroup label={t('tasks.detail.executorGroups.agents')}>
      {agents.map((agent) => <option value={agent.id} key={`agent:${agent.id}`}>{agentDisplayName(agent, t)}</option>)}
    </optgroup>
    <optgroup label={t('tasks.detail.executorGroups.groups')}>
      {groups.length > 0
        ? groups.map((group) => <option value={executorValue(null, group.id)} key={`group:${group.id}`}>{group.name}</option>)
        : <option value="__no_group_chats__" disabled>{t('tasks.detail.executorGroups.emptyGroups')}</option>}
    </optgroup>
  </>;
}
