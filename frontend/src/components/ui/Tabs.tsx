import { useId, useRef, type ReactNode } from 'react';

type TabItem<Key extends string> = {
  key: Key;
  label: ReactNode;
  shortLabel?: string;
  icon?: ReactNode;
  count?: number;
  panelId?: string;
};

type TabsProps<Key extends string> = {
  items: readonly TabItem<Key>[];
  value: Key;
  onChange: (key: Key) => void;
  label: string;
  idPrefix?: string;
  className?: string;
  orientation?: 'vertical' | 'horizontal';
};

/** One keyboard and sizing contract for page, context and dialog tabs. */
export function Tabs<Key extends string>({ items, value, onChange, label, idPrefix, className = '', orientation = 'horizontal' }: TabsProps<Key>) {
  const generatedId = useId();
  const prefix = idPrefix ?? generatedId;
  const nextKey = orientation === 'vertical' ? 'ArrowDown' : 'ArrowRight';
  const previousKey = orientation === 'vertical' ? 'ArrowUp' : 'ArrowLeft';
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  return (
    <div className={`ui-tabs ${className}`.trim()} role="tablist" aria-label={label} aria-orientation={orientation}>
      {items.map((item, index) => (
        <button
          key={item.key}
          ref={(button) => { buttons.current[index] = button; }}
          id={`${prefix}-tab-${item.key}`}
          className="ui-tab"
          type="button"
          role="tab"
          aria-label={item.shortLabel && typeof item.label === 'string' ? item.label : undefined}
          aria-selected={value === item.key}
          aria-controls={item.panelId}
          tabIndex={value === item.key ? 0 : -1}
          onClick={() => onChange(item.key)}
          onKeyDown={(event) => {
            let next: number;
            switch (event.key) {
              case nextKey: next = (index + 1) % items.length; break;
              case previousKey: next = (index - 1 + items.length) % items.length; break;
              case 'Home': next = 0; break;
              case 'End': next = items.length - 1; break;
              default: return;
            }
            event.preventDefault();
            onChange(items[next].key);
            buttons.current[next]?.focus();
          }}
        >
          {item.icon}
          <span className="ui-tab-label">{item.label}</span>
          {item.shortLabel && <span className="ui-tab-short" aria-hidden="true">{item.shortLabel}</span>}
          {item.count !== undefined ? <span className="ui-tab-count">{item.count}</span> : null}
        </button>
      ))}
    </div>
  );
}
