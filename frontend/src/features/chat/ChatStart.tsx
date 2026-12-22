import { ArrowUpRight, CalendarCheck, FileText, Lightbulb } from 'lucide-react';

import { useI18n } from '../../i18n';

/** A pair of speech bubbles echoes the app mark, without taking focus from the next action. */
export function ConversationIllustration() {
  return (
    <svg viewBox="0 0 168 104" aria-hidden="true" className="chat-illustration" fill="none" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
      <ellipse cx="84" cy="92" rx="54" ry="5" fill="var(--surface-subtle)" />
      <path d="M15 68Q-8 25 74 36T154 57" stroke="var(--color-primary-border)" strokeDasharray="2 6" />
      <g transform="rotate(-9 70 51)">
        <path d="M40 19h55a13 13 0 0 1 13 13v29a13 13 0 0 1-13 13H57L40 85V74a13 13 0 0 1-13-13V32a13 13 0 0 1 13-13Z" fill="var(--surface-active)" stroke="currentColor" />
        <path d="M43 38h47M43 49h24M43 60h14" stroke="currentColor" strokeWidth="3.5" />
      </g>
      <g transform="rotate(8 106 63)">
        <path d="M82 35h45a13 13 0 0 1 13 13v19a13 13 0 0 1-13 13v11l-15-11H82a13 13 0 0 1-13-13V48a13 13 0 0 1 13-13Z" fill="currentColor" stroke="currentColor" />
        <path d="M90 57h.1m14 0h.1m14 0h.1" stroke="var(--color-on-primary)" strokeWidth="7" />
      </g>
      <path d="M126 5q1 10 11 11-10 1-11 11-1-10-11-11 10-1 11-11Z" fill="var(--rail-highlight)" stroke="currentColor" />
      <path d="M17 18h8m-4-4v8m128 53h8m-4-4v8" stroke="currentColor" />
    </svg>
  );
}

export function PromptStarters({ onSelect }: { onSelect: (prompt: string) => void }) {
  const { t } = useI18n();
  const starters = [
    { icon: CalendarCheck, title: t('workspace.plan'), text: t('workspace.planPrompt') },
    { icon: FileText, title: t('workspace.summarize'), text: t('workspace.summaryPrompt') },
    { icon: Lightbulb, title: t('workspace.ideas'), text: t('workspace.ideaPrompt') },
  ];
  return (
    <div className="chat-starters">
      {starters.map(({ icon: Icon, title, text }) => (
        <button key={title} type="button" title={text} onClick={() => onSelect(text)}>
          <Icon size={18} aria-hidden="true" />
          <span>{title}</span>
          <ArrowUpRight size={15} aria-hidden="true" />
        </button>
      ))}
    </div>
  );
}
