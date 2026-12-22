import { expect, test } from 'vitest';
import type { UiMessageItem } from '../../types';
import { createChatDateFormatters } from './chatDateFormat';
import { createTimelineSelector } from './messageTimelineItems';

function message(time: string, content: string): UiMessageItem {
  return {
    id: time, clientId: time, agent_id: 'a', conversation_id: 'c',
    role: 'assistant', content, created_at: time,
  };
}

test('timeline skips invalid dates, spaces markers by a minute and reuses unchanged previews', () => {
  const select = createTimelineSelector(createChatDateFormatters('zh'));
  const messages = [
    message('invalid', 'skip'),
    message('2026-12-01T12:00:00Z', '  hello\nworld  '),
    message('2026-12-01T12:00:59Z', 'skip'),
    message('2026-12-01T12:01:00Z', 'x'.repeat(48)),
  ];
  const markers = select(messages);
  expect(markers.map(({ messageIndex, preview }) => [messageIndex, preview])).toEqual([[1, 'hello world'], [3, 'x'.repeat(48)]]);
  messages[3] = { ...messages[3], content: messages[3].content + ' more' };
  expect(select(messages)).toBe(markers);
  messages[3] = { ...messages[3], content: 'replacement' };
  const edited = select(messages);
  expect(edited[0]).toBe(markers[0]);
  expect(edited[1].preview).toBe('replacement');
});
