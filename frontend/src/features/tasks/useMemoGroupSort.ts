import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from 'react';
import type { MemoGroup } from '../../types';

interface Drag {
  pointer: number;
  row: HTMLButtonElement;
  from: number;
  to: number;
  startY: number;
  y: number;
  startScroll: number;
  pane: HTMLElement;
  frame?: number;
}

export function useMemoGroupSort(groups: MemoGroup[], onOrder: (groups: MemoGroup[]) => void) {
  const drag = useRef<Drag>();
  const dragged = useRef(false);
  const [preview, setPreview] = useState<{ from: number; to: number; offset: number }>();

  function cancel() {
    const current = drag.current;
    drag.current = undefined;
    if (current?.frame) cancelAnimationFrame(current.frame);
    setPreview(undefined);
  }

  useEffect(() => cancel, [groups]);

  function move(from: number, to: number) {
    if (from === to || to < 0 || to >= groups.length) return;
    const ordered = [...groups];
    ordered.splice(to, 0, ...ordered.splice(from, 1));
    onOrder(ordered);
  }

  function track(current: Drag) {
    const { pane, row, from, y } = current;
    const { top, bottom } = pane.getBoundingClientRect();
    const before = pane.scrollTop;
    if (y < top + 28) pane.scrollTop -= 8;
    else if (y > bottom - 28) pane.scrollTop += 8;
    current.frame = before !== pane.scrollTop ? requestAnimationFrame(() => track(current)) : undefined;

    const height = row.offsetHeight;
    const delta = y - current.startY + pane.scrollTop - current.startScroll;
    const offset = Math.max(-from * height, Math.min((groups.length - 1 - from) * height, delta));
    current.to = from + Math.round(offset / height);
    setPreview({ from, to: current.to, offset });
  }

  function start(event: PointerEvent<HTMLButtonElement>, from: number) {
    if (event.button !== 0 || !event.isPrimary) return;
    if (event.pointerType === 'touch' && !(event.target as Element).closest('.memo-grip')) return;
    const row = event.currentTarget;
    const pane = row.closest<HTMLElement>('.task-filters');
    if (!pane) return;
    row.setPointerCapture(event.pointerId);
    row.focus({ preventScroll: true });
    drag.current = { pointer: event.pointerId, row, pane, from, to: from,
      startY: event.clientY, y: event.clientY, startScroll: pane.scrollTop };
  }

  function update(event: PointerEvent<HTMLButtonElement>) {
    const current = drag.current;
    if (!current || current.pointer !== event.pointerId) return;
    if (!dragged.current && Math.abs(event.clientY - current.startY) < 5) return;
    dragged.current = true;
    current.y = event.clientY;
    if (!current.frame) track(current);
  }

  function finish(event: PointerEvent<HTMLButtonElement>) {
    const current = drag.current;
    if (!current || current.pointer !== event.pointerId) return;
    cancel();
    if (dragged.current) move(current.from, current.to);
  }

  function keyDown(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (event.key === 'Escape' && drag.current) {
      event.preventDefault();
      cancel();
    } else if (event.altKey && (event.key === 'ArrowUp' || event.key === 'ArrowDown')) {
      event.preventDefault();
      if (!drag.current) move(index, index + (event.key === 'ArrowUp' ? -1 : 1));
    }
  }

  function offset(index: number) {
    if (!preview) return;
    const { from, to } = preview;
    if (index === from) return `translateY(${preview.offset}px)`;
    if (index > from && index <= to) return 'translateY(-100%)';
    if (index < from && index >= to) return 'translateY(100%)';
    return undefined;
  }

  return { preview, dragged, start, update, finish, cancel, keyDown, offset };
}
