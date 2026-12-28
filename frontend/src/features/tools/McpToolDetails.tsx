import { useI18n } from '../../i18n';
import { ExpandableDescription } from './ExpandableDescription';

export function McpToolDetails({ description, inputSchema }: { description: string; inputSchema: unknown }) {
  const { t } = useI18n();

  return (
    <div className="mcp-tool-details">
      <ExpandableDescription description={description} />
      <details className="mcp-tool-details__schema">
        <summary>{t('tools.mcp.showSchema')}</summary>
        <pre>{JSON.stringify(inputSchema, null, 2)}</pre>
      </details>
    </div>
  );
}
