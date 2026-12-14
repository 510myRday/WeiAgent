import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';

import { vi } from 'vitest';

import { I18nProvider } from '../../i18n';
import { AvatarPopover } from './AvatarPopover';

test('avatar picker opens without a page backdrop and closes on outside click', async () => {
  const user = userEvent.setup();
  render(
    <I18nProvider>
      <div>
        <AvatarPopover
          icon="bot"
          color="#07c160"
          title="Avatar preview"
          pickerTitle="Choose avatar"
          colorLabel="Custom color"
          trigger={() => <button type="button">Change avatar</button>}
          onChange={() => {}}
        />
        <button type="button">Outside</button>
      </div>
    </I18nProvider>,
  );

  await user.click(screen.getByRole('button', { name: 'Change avatar' }));

  expect(screen.getByRole('dialog', { name: 'Choose avatar' })).toBeVisible();
  expect(document.querySelector('.popover-backdrop')).toBeNull();
  expect(screen.getByRole('button', { name: 'Change avatar' })).toHaveAttribute('aria-expanded', 'true');

  await user.click(screen.getByRole('button', { name: 'Outside' }));

  expect(screen.queryByRole('dialog', { name: 'Choose avatar' })).not.toBeInTheDocument();
});

test('uses a native color picker for arbitrary avatar colors', async () => {
  const user = userEvent.setup();
  const onChange = vi.fn();
  render(
    <I18nProvider>
      <AvatarPopover
        icon="bot"
        color="#07c160"
        title="Avatar preview"
        pickerTitle="Choose avatar"
        colorLabel="Custom color"
        trigger={() => <button type="button">Change avatar</button>}
        onChange={onChange}
      />
    </I18nProvider>,
  );

  await user.click(screen.getByRole('button', { name: 'Change avatar' }));

  const colorInput = screen.getByLabelText('Custom color');
  expect(colorInput).toHaveAttribute('type', 'color');
  expect(colorInput).toHaveValue('#07c160');

  fireEvent.change(colorInput, { target: { value: '#123abc' } });
  expect(onChange).toHaveBeenCalledWith({ icon: 'bot', color: '#123abc' });
});
