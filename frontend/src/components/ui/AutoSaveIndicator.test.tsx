import { act, render, screen } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';

import { AutoSaveIndicator } from './AutoSaveIndicator';

const t = (path: string) => path;

afterEach(() => {
  vi.useRealTimers();
});

test('keeps idle save state out of the layout', () => {
  render(<AutoSaveIndicator status="idle" t={t} />);

  expect(screen.queryByRole('status')).not.toBeInTheDocument();
});

test('retires the saved state after the confirmation window', () => {
  vi.useFakeTimers();
  const view = render(<AutoSaveIndicator status="idle" t={t} />);

  view.rerender(<AutoSaveIndicator status="saved" t={t} />);
  expect(screen.getByText('tools.autoSave.saved')).toBeInTheDocument();

  act(() => {
    vi.advanceTimersByTime(1799);
  });
  expect(screen.getByText('tools.autoSave.saved')).toBeInTheDocument();

  act(() => {
    vi.advanceTimersByTime(1);
  });
  expect(screen.queryByText('tools.autoSave.saved')).not.toBeInTheDocument();
});

test('persistent indicators keep the current status visible between edits', () => {
  vi.useFakeTimers();
  const view = render(<AutoSaveIndicator persistent status="idle" t={t} />);
  expect(screen.getByRole('status')).toHaveTextContent('tools.autoSave.idle');
  view.rerender(<AutoSaveIndicator persistent status="saved" t={t} />);
  act(() => { vi.advanceTimersByTime(6000); });
  expect(screen.getByRole('status')).toHaveTextContent('tools.autoSave.saved');
});
