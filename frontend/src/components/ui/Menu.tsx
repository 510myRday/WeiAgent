import { Children, cloneElement, isValidElement, useEffect, useRef, type HTMLAttributes, type ReactElement } from 'react';

/** Shared keyboard behavior for action menus; selection remains owned by the caller. */
export function Menu({ children, onClose, ...props }: HTMLAttributes<HTMLDivElement> & { onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const menu = ref.current;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const frame = requestAnimationFrame(() => {
      if (!ref.current?.contains(document.activeElement)) ref.current?.querySelector<HTMLElement>('button:not(:disabled)')?.focus();
    });
    return () => {
      cancelAnimationFrame(frame);
      if (document.activeElement === document.body || menu?.contains(document.activeElement)) previous?.focus();
    };
  }, []);
  return <div {...props} ref={ref} role="menu" tabIndex={-1} onKeyDown={(event) => {
    if (event.key === 'Escape') { event.preventDefault(); event.stopPropagation(); onClose(); return; }
    if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return;
    event.preventDefault();
    const items = Array.from(ref.current?.querySelectorAll<HTMLButtonElement>('button:not(:disabled)') ?? []);
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? items.length - 1 : (index + (event.key === 'ArrowDown' ? 1 : -1) + items.length) % items.length;
    items[next]?.focus();
  }}>
    {Children.map(children, (child) => isValidElement(child) && child.type === 'button'
      ? cloneElement(child as ReactElement<{ role?: string }>, { role: (child.props as { role?: string }).role ?? 'menuitem' })
      : child)}
  </div>;
}
