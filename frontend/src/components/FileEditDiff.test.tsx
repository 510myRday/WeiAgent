import { render, screen } from '@testing-library/react';

import { I18nProvider } from '../i18n';
import { ToolCallCard } from './ToolCallCard';
import { FeedbackProvider } from './ui/FeedbackProvider';

test('approval shows requested replacements with the command and replace-all scope', async () => {
  render(
    <I18nProvider><FeedbackProvider>
      <ToolCallCard
        agentId="a"
        toolName="multi_file_operation"
        status="pending_approval"
        onApprove={() => {}}
        arguments={{
          command: 'edit config.txt',
          operations: [{ type: 'edit', path: 'config.txt', edits: [{ old_string: 'old', new_string: 'new', replace_all: true }] }],
        }}
      />
    </FeedbackProvider></I18nProvider>,
  );
  expect(screen.getByText('edit config.txt')).toBeInTheDocument();
  expect(await screen.findByText('@@ 替换所有精确匹配项')).toBeInTheDocument();
  expect(screen.getByText('-old')).toHaveClass('tool-card__diff-remove');
  expect(screen.getByText('+new')).toHaveClass('tool-card__diff-add');
});

test('completed card shows actual diff once, preserving warnings and truncation notices', async () => {
  render(
    <I18nProvider><FeedbackProvider>
      <ToolCallCard
        agentId="a"
        toolName="multi_file_operation"
        status="completed"
        arguments={{}}
        result={{
          stdout: 'review indentation',
          structured_content: {
            diffs: [{ kind: 'edit', path: 'a.ts', diff: '@@ -1 +1 @@\n-  old\n+  <new>\n', truncated: true }],
            omitted: 2,
          },
        }}
      />
    </FeedbackProvider></I18nProvider>,
  );
  expect(await screen.findByText('实际文件变更')).toBeInTheDocument();
  expect(screen.getByText('edit · a.ts')).toBeInTheDocument();
  expect(screen.getByText('+ <new>').textContent).toBe('+  <new>');
  expect(screen.getByText('review indentation')).toBeInTheDocument();
  expect(screen.getByText('预览已截断或不可用')).toBeInTheDocument();
  expect(screen.getByText('另有 2 个文件未展示预览')).toBeInTheDocument();
  expect(screen.queryByText(/"diffs"/)).not.toBeInTheDocument();
});
