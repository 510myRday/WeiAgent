import { act, renderHook } from '@testing-library/react';
import { afterEach, expect, test, vi } from 'vitest';
import type { ReactNode } from 'react';
import { I18nProvider } from '../i18n';
import { FeedbackProvider } from '../components/ui';
import { useClipboard } from './useClipboard';

afterEach(() => { vi.unstubAllGlobals(); vi.restoreAllMocks(); });

test('clipboard fallback removes its temporary input and restores focus when copying throws', async () => {
  const previousClipboard = Object.getOwnPropertyDescriptor(navigator, 'clipboard');
  const previousExec = Object.getOwnPropertyDescriptor(document, 'execCommand');
  Object.defineProperty(navigator, 'clipboard', { configurable: true, value: undefined });
  Object.defineProperty(document, 'execCommand', { configurable: true, value: vi.fn(() => { throw new Error('unavailable'); }) });
  const button = document.createElement('button');
  button.textContent = 'Keep focus';
  document.body.appendChild(button);
  button.focus();
  const wrapper = ({ children }: { children: ReactNode }) => <I18nProvider><FeedbackProvider>{children}</FeedbackProvider></I18nProvider>;
  const { result, unmount } = renderHook(() => useClipboard(), { wrapper });
  try {
    let copied = true;
    await act(async () => { copied = await result.current.copy('example'); });
    expect(copied).toBe(false);
    expect(document.querySelector('textarea[readonly]')).toBeNull();
    expect(button).toHaveFocus();
  } finally {
    unmount();
    button.remove();
    if (previousClipboard) Object.defineProperty(navigator, 'clipboard', previousClipboard); else Reflect.deleteProperty(navigator, 'clipboard');
    if (previousExec) Object.defineProperty(document, 'execCommand', previousExec); else Reflect.deleteProperty(document, 'execCommand');
  }
});
