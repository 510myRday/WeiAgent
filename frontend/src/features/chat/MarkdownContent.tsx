import { lazy, memo, Suspense, useMemo } from 'react';
import { useI18n } from '../../i18n';
import {
  normalizeChannelFileMarkers,
  normalizeLooseStrongMarkdown,
  normalizeMathMarkdown,
} from './markdownFormatting';
const MarkdownRenderer = lazy(() => import('./MarkdownRenderer'));

type MarkdownContentProps = {
  content: string;
};

export const MarkdownContent = memo(function MarkdownContent({ content }: MarkdownContentProps) {
  const { t } = useI18n();
  const normalized = useMemo(
    () => normalizeMathMarkdown(normalizeChannelFileMarkers(normalizeLooseStrongMarkdown(content), t('chat.attachment'))),
    [content, t],
  );
  return <Suspense fallback={<span className="markdown-loading-content">{content}</span>}><MarkdownRenderer content={normalized} /></Suspense>;
});
