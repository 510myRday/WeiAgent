import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { useState } from 'react';
import { expect, test } from 'vitest';

import { runA11yCheck } from '../../test/a11y';
import { Dialog } from './Dialog';
import { FeedbackProvider, useFeedback } from './FeedbackProvider';
import { I18nProvider } from '../../i18n';
import { SearchInput } from './SearchInput';

test('SearchInput has an accessible name', async () => {
  const { container } = render(
    <I18nProvider><SearchInput value="" onChange={() => undefined} placeholder="Search conversations" /></I18nProvider>,
  );

  expect(screen.getByRole('textbox', { name: 'Search conversations' })).toBeInTheDocument();
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
});

test('Dialog isolates the background and restores it after closing', async () => {
  const { container, unmount } = render(
    <>
      <button type="button">Background action</button>
      <Dialog open title="Confirm" closeLabel="Close" onClose={() => undefined}>
        <button type="button">Confirm action</button>
      </Dialog>
    </>,
  );

  await waitFor(() => expect(container).toHaveAttribute('inert'));
  expect((await runA11yCheck(document.querySelector('.dialog-backdrop')!)).violations).toHaveLength(0);

  unmount();
  expect(container).not.toHaveAttribute('inert');
});

test('plain dialog backdrops opt out of full-screen blur', () => {
  render(
    <Dialog open backdrop="plain" title="Preview" closeLabel="Close" onClose={() => undefined}>
      <img alt="Preview" />
    </Dialog>,
  );
  expect(document.querySelector('.dialog-backdrop')).toHaveClass('dialog-backdrop--plain');
});

test('closing an editor through a nested confirmation always releases the background', async () => {
  localStorage.setItem('weiagent-locale', 'en');
  function Editor() {
    const [open, setOpen] = useState(true);
    const { confirm } = useFeedback();
    return <><button type="button">Background action</button><Dialog open={open} title="Editor" closeLabel="Close editor" onClose={() => { void confirm({ message: 'Discard?' }).then((accepted) => { if (accepted) setOpen(false); }); }}><input aria-label="Edit name" /></Dialog></>;
  }
  const { container } = render(<I18nProvider><FeedbackProvider><Editor /></FeedbackProvider></I18nProvider>);
  fireEvent.click(screen.getByRole('button', { name: 'Close editor' }));
  fireEvent.click(await screen.findByRole('button', { name: 'Confirm' }));
  await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Editor' })).not.toBeInTheDocument());
  expect(container).not.toHaveAttribute('inert');
  expect(container).not.toHaveAttribute('aria-hidden');
  expect(document.body.style.overflow).not.toBe('hidden');
});
