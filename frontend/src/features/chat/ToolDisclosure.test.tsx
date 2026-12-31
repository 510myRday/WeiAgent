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

test.each(['t3_code_config', 't3_code_delegate', 'multi_file_operation', 'multi_edit_file'])(
  'shows the original tool name %s in the localized summary',
  (name) => {
    const tool: ToolCallState = { call_id: 'call', name, arguments: {}, status: 'completed' };
    render(
      <I18nProvider>
        <FeedbackProvider>
          <ToolDisclosure agentId="agent-1" tool={tool} mcpServers={[]} />
        </FeedbackProvider>
      </I18nProvider>,
    );

    expect(screen.getByRole('button', { expanded: false })).toHaveTextContent(name);
  },
);

test.each([
  ['t3_code_config', '注册 T3 项目', { action: 'project_create', title: 'demo', workspace_root: '/work/demo' }],
  ['t3_code_delegate', '归档 T3 线程', { action: 'archive', thread: 'thread-1' }],
] as const)('shows the approval action once and preserves the parameters for %s', async (name, label, args) => {
  const tool: ToolCallState = {
    call_id: 'call', name, status: 'pending_approval',
    arguments: { justification: label, command: `${label} · ${JSON.stringify(args)}` },
  };
  const { container } = render(
    <I18nProvider>
      <FeedbackProvider>
        <ToolDisclosure agentId="agent-1" tool={tool} mcpServers={[]} onApprove={() => {}} />
      </FeedbackProvider>
    </I18nProvider>,
  );

  expect(screen.getByRole('button', { expanded: true })).toHaveTextContent('等待工具审批');
  expect(await screen.findByText(label)).toBeVisible();
  expect(container.textContent?.split(label)).toHaveLength(2);
  expect(container.querySelector('pre')?.textContent).toBe(JSON.stringify(args, null, 2));
  expect(screen.getByRole('button', { name: '允许一次' })).toBeEnabled();
  expect(screen.getByRole('button', { name: '拒绝' })).toBeEnabled();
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
