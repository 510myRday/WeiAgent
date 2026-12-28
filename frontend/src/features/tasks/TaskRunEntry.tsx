import { useEffect, useState } from 'react';
import { Bot, Clock3, ExternalLink, FileText, Users } from 'lucide-react';
import { readConversationMessages } from '../../api';
import { StatusBadge, Button, Dialog } from '../../components/ui';
import { useI18n } from '../../i18n';
import type { AssistantTaskRun } from '../../types';
import { HtmlPreviewProvider } from '../chat/HtmlPreviewProvider';
import { MarkdownContent } from '../chat/MarkdownContent';
import { formatTaskTime } from './taskPresentation';

type TaskRunEntryProps = {
  run: AssistantTaskRun;
  executor: string;
  onOpenConversation: (scopeId: string, conversationId: string) => void;
};

export function TaskRunEntry({ run, executor, onOpenConversation }: TaskRunEntryProps) {
  const { t, locale } = useI18n();
  const [showResult, setShowResult] = useState(false);
  const hasResult = Boolean(run.output_preview?.trim() || run.error?.trim());
  const time = formatTaskTime(run.started_at, locale);
  const status = t(`tasks.runStatus.${run.status}`, undefined, run.status);
  const ExecutorIcon = run.group_id ? Users : Bot;

  return (
    <li className="task-run-entry">
      <StatusBadge className="task-status" status={run.status}>{status}</StatusBadge>
      <span className="task-run-agent" title={executor}>
        <ExecutorIcon size={16} aria-hidden="true" />
        <span>{executor}</span>
      </span>
      <time dateTime={run.started_at}><Clock3 size={14} aria-hidden="true" />{time} · {t(run.trigger_type === 'scheduled' ? 'tasks.plan.automatic' : 'tasks.plan.manual')}</time>
      <div className="task-run-actions">
        <Button
          size="sm"
          icon={<FileText size={14} aria-hidden="true" />}
          aria-haspopup="dialog"
          disabled={!hasResult}
          title={hasResult ? undefined : t('tasks.detail.noResult')}
          onClick={() => setShowResult(true)}
        >
          {t('tasks.detail.viewResult')}
        </Button>
        <Button
          size="sm"
          icon={<ExternalLink size={14} aria-hidden="true" />}
          onClick={() => onOpenConversation(run.group_id ? `group:${run.group_id}` : run.agent_id, run.conversation_id)}
        >
          {t('tasks.detail.openRun')}
        </Button>
      </div>
      {showResult ? (
        <Dialog
          open
          className="task-result-dialog"
          title={t('tasks.detail.resultTitle')}
          description={`${executor} · ${time} · ${status}`}
          closeLabel={t('common.close')}
          onClose={() => setShowResult(false)}
        >
          <TaskRunResult run={run} />
        </Dialog>
      ) : null}
    </li>
  );
}

// task_output_preview saves up to 4,000 Unicode characters of the final assistant reply.
const PREVIEW_LIMIT = 4000;

function TaskRunResult({ run }: { run: AssistantTaskRun }) {
  const { t } = useI18n();
  const { conversation_id, finished_at, output_preview } = run;
  const preview = output_preview ?? '';
  const mayBeTruncated = [...preview].length === PREVIEW_LIMIT;
  const [fullText, setFullText] = useState<string | null>();
  useEffect(() => {
    if (!mayBeTruncated) return;
    let closed = false;
    async function loadResult() {
      let cursor: string | undefined;
      do {
        const page = await readConversationMessages(conversation_id, cursor);
        if (closed) return;
        // Follow-up messages in this conversation do not belong to this run.
        const reply = page.messages.slice().reverse().find((message) =>
          message.role === 'assistant' && message.content.startsWith(preview)
          && (!finished_at || Date.parse(message.created_at) <= Date.parse(finished_at)),
        );
        if (reply) {
          setFullText(reply.content);
          return;
        }
        cursor = page.has_more ? page.next_cursor ?? undefined : undefined;
      } while (cursor);
      setFullText(null);
    }
    void loadResult().catch(() => { if (!closed) setFullText(null); });
    return () => { closed = true; };
  }, [conversation_id, finished_at, mayBeTruncated, preview]);

  return (
    <HtmlPreviewProvider>
      {run.error ? <p className="error-text task-result-error">{run.error}</p> : null}
      {mayBeTruncated && !fullText ? (
        <p className="form-field-hint" role="status">
          {fullText === null ? t('tasks.detail.previewOnly') : t('sidebar.loading')}
        </p>
      ) : null}
      {preview ? <div className="message-markdown"><MarkdownContent content={fullText ?? preview} /></div> : null}
    </HtmlPreviewProvider>
  );
}
