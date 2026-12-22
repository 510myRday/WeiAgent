import type { UiMessageItem } from '../../types';
import type { ChatDateFormatters } from './chatDateFormat';
import type { MessageTimelineItem } from './MessageTimeline';

/** Keep one selector per locale. Unchanged history retains its formatted
 * markers and the timeline can skip rendering during streamed text updates. */
export function createTimelineSelector(formatters: ChatDateFormatters) {
  const cache = new WeakMap<UiMessageItem, { time: number; preview?: string }>();
  let previous: MessageTimelineItem[] = [];
  let previousTimes: number[] = [];

  return (messages: UiMessageItem[]) => {
    const items: MessageTimelineItem[] = [];
    const times: number[] = [];
    let last = -Infinity;
    for (let index = 0; index < messages.length; index++) {
      const message = messages[index];
      let entry = cache.get(message);
      if (!entry) {
        entry = { time: Date.parse(message.created_at) };
        cache.set(message, entry);
      }
      const { time } = entry;
      if (!Number.isFinite(time) || time - last < 60_000) continue;
      last = time;
      const prior = previous[items.length];
      const sameTime = previousTimes[items.length] === time;
      const preview = entry.preview ??= message.content.trim().replace(/\s+/g, ' ').slice(0, 48);
      items.push(sameTime && prior.messageIndex === index && prior.preview === preview ? prior : {
        messageIndex: index,
        dateLabel: sameTime ? prior.dateLabel : formatters.markerDate.format(time),
        timeLabel: sameTime ? prior.timeLabel : formatters.markerTime.format(time),
        preview,
      });
      times.push(time);
    }
    if (previous.length === items.length && items.every((item, i) => item === previous[i])) return previous;
    previous = items;
    previousTimes = times;
    return items;
  };
}
