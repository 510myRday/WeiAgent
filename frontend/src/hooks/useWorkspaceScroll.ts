import { useLayoutEffect } from 'react';
import { readSessionValue, writeSessionValue } from './useSessionState';

export function useWorkspaceScroll(key: string) {
  useLayoutEffect(() => {
    let panes: HTMLElement[] = [];
    let frame = 0;
    const restore = () => {
      if (!Array.from(document.querySelectorAll('.main-pane:not(.panel-loading)')).some((pane) => !pane.closest('[hidden]'))) return;
      panes = Array.from(document.querySelectorAll<HTMLElement>('.config-main, .context-pane > .list-stack'))
        .filter((pane) => !pane.closest('[hidden]'));
      observer.disconnect();
      frame = requestAnimationFrame(() => {
        panes.forEach((pane, index) => { pane.scrollTop = readSessionValue(`scroll:${key}:${index}`, 0); });
      });
    };
    const observer = new MutationObserver(restore);
    observer.observe(document.getElementById('root') ?? document.body, { childList: true, subtree: true });
    restore();
    return () => {
      cancelAnimationFrame(frame);
      observer.disconnect();
      panes.forEach((pane, index) => { writeSessionValue(`scroll:${key}:${index}`, pane.scrollTop); });
    };
  }, [key]);
}
