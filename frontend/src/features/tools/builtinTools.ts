import { Globe, Image, ListChecks, Terminal } from 'lucide-react';
import type { useI18n } from '../../i18n';
import { CodingAgentIcon } from './builtinToolIcons';

type Translate = ReturnType<typeof useI18n>['t'];

export function builtinTools(t: Translate) {
  return [
    {
      key: 'terminal', icon: Terminal,
      name: t('tools.terminal.name'), description: t('tools.terminal.description'), enabled: t('tools.terminal.enabled'),
    },
    {
      key: 'web_search', icon: Globe,
      name: t('tools.webSearch.name'), description: t('tools.webSearch.description'), enabled: t('tools.webSearch.enabled'),
    },
    {
      key: 'task_planning', icon: ListChecks,
      name: t('tools.taskPlanning.name'), description: t('tools.taskPlanning.description'), enabled: t('tools.taskPlanning.enabled'),
    },
    {
      key: 'image_generation', icon: Image,
      name: t('tools.imageGeneration.name'), description: t('tools.imageGeneration.description'), enabled: t('tools.imageGeneration.enabled'),
    },
    {
      key: 'coding_agent', icon: CodingAgentIcon,
      name: t('tools.codingAgent.name'), description: t('tools.codingAgent.description'), enabled: t('tools.codingAgent.enabled'),
    },
  ] as const;
}

export type BuiltinToolKey = ReturnType<typeof builtinTools>[number]['key'];
