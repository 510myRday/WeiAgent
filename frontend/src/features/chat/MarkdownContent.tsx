import { lazy, memo, Suspense, useMemo } from 'react';
import {
  normalizeLooseStrongMarkdown,
  normalizeMathMarkdown,
} from './markdownFormatting';
const MarkdownRenderer = lazy(() => import('./MarkdownRenderer'));

type MarkdownContentProps = {
  content: string;
};

export const MarkdownContent = memo(function MarkdownContent({ content }: MarkdownContentProps) {
  const normalized = useMemo(
    () => normalizeMathMarkdown(normalizeLooseStrongMarkdown(content)),
    [content],
  );
  return <Suspense fallback={<span className="markdown-loading-content">{content}</span>}><MarkdownRenderer content={normalized} /></Suspense>;
});
