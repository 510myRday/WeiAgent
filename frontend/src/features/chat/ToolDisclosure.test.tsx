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

test.each(['compact', 'pretty', 'structured only'])('shows one T3 project list for %s output', async (format) => {
  const data = { action: 'projects', data: { projects: [{ title: 'WeiAgent' }] } };
  const stdout = format === 'structured only' ? '' : JSON.stringify(data, null, format === 'pretty' ? 2 : 0);
  const tool: ToolCallState = {
    call_id: 'projects', name: 't3_code_config', arguments: { action: 'projects' }, status: 'completed',
    result: { stdout, structured_content: data, exit_code: 0, runtime: 'builtin_t3_code' },
  };
  const { container } = render(
    <I18nProvider><FeedbackProvider>
      <ToolDisclosure agentId="agent-1" tool={tool} mcpServers={[]} />
    </FeedbackProvider></I18nProvider>,
  );
  fireEvent.click(screen.getByRole('button', { expanded: false }));
  expect(await screen.findByText('终端输出')).toBeVisible();
  expect(container.querySelector('.tool-card__output--stdout')?.textContent).toBe(JSON.stringify(data, null, 2));
});

test('keeps a T3 report and distinct thread metadata', async () => {
  const tool: ToolCallState = {
    call_id: 'report', name: 't3_code_delegate', arguments: {}, status: 'completed',
    result: { stdout: 'Tests passed', structured_content: { thread_id: 'thread-1' }, exit_code: 0 },
  };
  render(
    <I18nProvider><FeedbackProvider>
      <ToolDisclosure agentId="agent-1" tool={tool} mcpServers={[]} />
    </FeedbackProvider></I18nProvider>,
  );
  fireEvent.click(screen.getByRole('button', { expanded: false }));
  expect(await screen.findByText('Tests passed')).toBeVisible();
  expect(screen.getByText(/thread-1/)).toBeVisible();
});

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
