import { lazy, memo, Suspense, useMemo } from 'react';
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
  const normalized = useMemo(
    () => normalizeMathMarkdown(normalizeChannelFileMarkers(normalizeLooseStrongMarkdown(content))),
    [content],
  );
  return <Suspense fallback={<span className="markdown-loading-content">{content}</span>}><MarkdownRenderer content={normalized} /></Suspense>;
});
