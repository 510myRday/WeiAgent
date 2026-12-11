import { fireEvent, render, screen } from '@testing-library/react';
import { beforeEach, expect, test } from 'vitest';

import { I18nProvider } from '../../i18n';
import { FeedbackProvider } from '../../components/ui';
import type { ToolCallState } from '../../types';
import { ToolDisclosure } from './ToolDisclosure';

function generatedImageTool(): ToolCallState {
  return {
    call_id: 'generate-image-call',
    name: 'generate_image',
    arguments: { prompt: 'A calm lake' },
    status: 'completed',
    result: {
      stdout: '图片生成成功',
      stderr: '',
      exit_code: 0,
      runtime: 'builtin_generate_image',
      attachments: [],
    },
  };
}

beforeEach(() => {
  localStorage.clear();
  localStorage.setItem('weiagent-locale', 'zh');
});

test('auto-expands a completed image generation result without forcing it open again after collapse', () => {
  const { container, rerender } = render(
    <I18nProvider>
      <FeedbackProvider>
        <ToolDisclosure agentId="agent-1" tool={generatedImageTool()} mcpServers={[]} />
      </FeedbackProvider>
    </I18nProvider>,
  );

  const toggle = screen.getByRole('button', { expanded: true });
  expect(container.querySelector('.message-tool')).toHaveClass('is-open');

  fireEvent.click(toggle);
  expect(toggle).toHaveAttribute('aria-expanded', 'false');

  rerender(
    <I18nProvider>
      <FeedbackProvider>
        <ToolDisclosure agentId="agent-1" tool={generatedImageTool()} mcpServers={[]} />
      </FeedbackProvider>
    </I18nProvider>,
  );
  expect(toggle).toHaveAttribute('aria-expanded', 'false');
});
