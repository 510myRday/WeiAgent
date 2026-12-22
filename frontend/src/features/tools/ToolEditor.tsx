import { lazy, Suspense } from 'react';
import { useI18n } from '../../i18n';
import type { Agent, ModelProvider } from '../../types';
import type { BuiltinToolKey } from './builtinTools';

const editors = {
  web_search: lazy(() => import('../settings/WebSearchToolSettings').then((m) => ({ default: m.WebSearchToolSettings }))),
  task_planning: lazy(() => import('../settings/TaskPlanningToolSettings').then((m) => ({ default: m.TaskPlanningToolSettings }))),
  image_generation: lazy(() => import('../settings/ImageGenerationToolSettings').then((m) => ({ default: m.ImageGenerationToolSettings }))),
  coding_agent: lazy(() => import('../settings/CodingAgentToolSettings').then((m) => ({ default: m.CodingAgentToolSettings }))),
};

type ToolEditorProps = {
  tool: Exclude<BuiltinToolKey, 'terminal'>;
  providers: ModelProvider[];
  onOpenProviderSettings?: () => void;
  onOpenIpProxies?: () => void;
} & (
  | { scope: 'agent'; agentId: string; onBack: () => void }
  | { scope: 'defaults'; agents: Agent[] }
);

export function ToolEditor({ tool, ...props }: ToolEditorProps) {
  const { t } = useI18n();
  const Editor = editors[tool];
  return (
    <Suspense fallback={<div role="status">{t('sidebar.loading')}</div>}>
      <Editor key={props.scope === 'agent' ? props.agentId : 'defaults'} {...props} />
    </Suspense>
  );
}
