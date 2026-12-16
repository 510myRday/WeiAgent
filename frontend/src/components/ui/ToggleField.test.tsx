import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { expect, test, vi } from 'vitest';
import { readFileSync } from 'node:fs';
import { Toggle } from './Toggle';
import { ToggleField } from './ToggleField';

test('a toggle inside a form field keeps the same fixed size as a standalone toggle', () => {
  const stylesheet = document.createElement('style');
  stylesheet.textContent = [
    'src/styles/components/controls.css',
    'src/styles/components/panels.css',
  ].map((path) => readFileSync(path, 'utf8')).join('\n');
  document.head.append(stylesheet);
  try {
    render(<>
      <Toggle label="Standalone" checked onChange={() => {}} />
      <ToggleField label="Setting" hint="Setting description" checked onChange={() => {}} />
    </>);
    const standalone = getComputedStyle(screen.getByRole('checkbox', { name: 'Standalone' }).parentElement!);
    const field = getComputedStyle(screen.getByRole('checkbox', { name: 'Setting' }).parentElement!);
    expect(standalone.width).toBe('52px');
    expect(field.width).toBe(standalone.width);
    expect(field.height).toBe(standalone.height);
    expect(field.flexGrow).toBe('0');
    expect(field.flexShrink).toBe('0');
  } finally {
    stylesheet.remove();
  }
});

test('each setting label controls its own toggle and exposes its help text', async () => {
  const user = userEvent.setup();
  function Settings() {
    const [reminders, setReminders] = useState(false);
    const [digest, setDigest] = useState(false);
    return <>
      <ToggleField label="Reminders" hint="Push a reminder when due." checked={reminders} onChange={setReminders} />
      <ToggleField label="Daily digest" checked={digest} onChange={setDigest} />
    </>;
  }
  render(<Settings />);
  await user.click(screen.getByText('Reminders'));
  expect(screen.getByRole('checkbox', { name: 'Reminders' })).toBeChecked();
  expect(screen.getByRole('checkbox', { name: 'Reminders' })).toHaveAccessibleDescription('Push a reminder when due.');
  expect(screen.getByRole('checkbox', { name: 'Daily digest' })).not.toBeChecked();
});

test('toggles work from the keyboard and disabled settings cannot change', async () => {
  const user = userEvent.setup();
  const change = vi.fn();
  const disabledChange = vi.fn();
  render(<>
    <ToggleField label="Reminders" checked={false} onChange={change} />
    <ToggleField label="Locked setting" checked={false} onChange={disabledChange} disabled />
  </>);
  await user.tab();
  expect(screen.getByRole('checkbox', { name: 'Reminders' })).toHaveFocus();
  await user.keyboard(' ');
  expect(change).toHaveBeenCalledWith(true);
  await user.click(screen.getByText('Locked setting'));
  expect(disabledChange).not.toHaveBeenCalled();
});
