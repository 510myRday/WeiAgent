import { fireEvent, render, screen } from '@testing-library/react';
import { expect, test, vi } from 'vitest';
import { Button, IconButton } from './Button';

test('shared sizes preserve button behavior, variant, accessible name and zero content', () => {
  const click = vi.fn();
  render(<><Button size="sm" variant="primary" onClick={click}>0</Button><IconButton size="lg" label="Inspect" variant="ghost" disabled>+</IconButton></>);
  const compact = screen.getByRole('button', { name: '0' });
  expect(compact).toHaveAttribute('type', 'button');
  expect(compact).toHaveClass('button-primary', 'button-size-sm');
  fireEvent.click(compact);
  expect(click).toHaveBeenCalledOnce();
  const large = screen.getByRole('button', { name: 'Inspect' });
  expect(large).toHaveClass('icon-button-size-lg', 'icon-button-ghost');
  expect(large).toBeDisabled();
  expect(large).not.toHaveAttribute('size');
});
