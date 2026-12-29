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

/** Standalone documents share the renderer without rewriting chat attachment markers. */
export const MarkdownDocument = memo(function MarkdownDocument({ content }: MarkdownContentProps) {
  return (
    <Suspense fallback={<span className="markdown-loading-content">{content}</span>}>
      <MarkdownRenderer content={content} />
    </Suspense>
  );
});

export const MarkdownContent = memo(function MarkdownContent({ content }: MarkdownContentProps) {
  const { t } = useI18n();
  const normalized = useMemo(
    () => normalizeMathMarkdown(normalizeChannelFileMarkers(normalizeLooseStrongMarkdown(content), t('chat.attachment'))),
    [content, t],
  );
  return <MarkdownDocument content={normalized} />;
});
