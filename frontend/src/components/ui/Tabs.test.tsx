import { fireEvent, render, screen } from '@testing-library/react';
import { useState } from 'react';
import { expect, test } from 'vitest';
import { Tabs } from './Tabs';
import { runA11yCheck } from '../../test/a11y';

test('tabs share one keyboard stop and activate with arrows, Home and End', async () => {
  function Example() {
    const [value, setValue] = useState('first');
    return <><Tabs idPrefix="example" label="Sections" value={value} onChange={setValue} items={[
      { key: 'first', label: 'First', panelId: 'first-panel' },
      { key: 'second', label: 'Second', panelId: 'second-panel', count: 0 },
    ]} /><div id="first-panel" role="tabpanel" aria-labelledby="example-tab-first" hidden={value !== 'first'}>First content</div><div id="second-panel" role="tabpanel" aria-labelledby="example-tab-second" hidden={value !== 'second'}>Second content</div></>;
  }
  const { container } = render(<Example />);
  const [first, second] = screen.getAllByRole('tab');
  expect(first).toHaveAttribute('tabindex', '0');
  expect(second).toHaveAttribute('tabindex', '-1');
  fireEvent.keyDown(first, { key: 'ArrowLeft' });
  expect(second).toHaveFocus();
  expect(second).toHaveAttribute('aria-selected', 'true');
  fireEvent.keyDown(second, { key: 'Home' });
  expect(first).toHaveFocus();
  fireEvent.keyDown(first, { key: 'End' });
  expect(second).toHaveFocus();
  expect(screen.getByRole('tabpanel')).toHaveTextContent('Second content');
  expect((await runA11yCheck(container)).violations).toHaveLength(0);
});
