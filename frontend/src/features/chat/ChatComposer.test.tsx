import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { createRef, useState, type ComponentProps } from 'react';

import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import { ChatComposer, QueuedMessages, type ChatComposerHandle, type QueuedChatMessage } from './ChatComposer';

const usage = {
  input_tokens: 0,
  output_tokens: 0,
  cache_write_tokens: 0,
  cache_read_tokens: 0,
  total_tokens: 0,
  cost_usd: null,
};

beforeEach(() => {
  localStorage.clear();
  localStorage.setItem('weiagent-locale', 'zh');
  composerTestKey += 1;
});

let composerTestKey = 0;

function renderComposer(overrides: Partial<ComponentProps<typeof ChatComposer>> = {}) {
  const defaults = getComposerDefaults();
  return render(
    <I18nProvider>
      <FeedbackProvider>
        <ChatComposer
          {...defaults}
          {...overrides}
        />
      </FeedbackProvider>
    </I18nProvider>,
  );
}

function getComposerDefaults(): ComponentProps<typeof ChatComposer> {
  return {
    disabled: false,
    placeholder: '输入消息',
    inputLabel: '消息',
    isSending: false,
    isSavingModel: false,
    isModelSavePending: false,
    draftKey: `chat-composer-test-${composerTestKey}`,
    supportsImages: true,
    usage,
    contextSize: 128000,
    onUnsupportedImage: vi.fn(),
    onSend: vi.fn(),
    onSteer: vi.fn(),
    onStop: vi.fn(),
  };
}

test('does not duplicate the thinking selector in the composer toolbar', () => {
  const { container } = renderComposer();

  const toolbar = container.querySelector('.composer-toolbar');
  expect(toolbar).not.toBeNull();
  expect(screen.queryByRole('button', { name: '思考' })).not.toBeInTheDocument();
  expect(toolbar?.querySelector('.composer-settings-toggle')).toBeNull();
  expect(toolbar?.querySelector('.composer-detail-controls')).toBeNull();
});

test('adds an image dropped onto the composer', async () => {
  const { container } = renderComposer();
  const composerBox = container.querySelector('.composer-box');
  const image = new File(['image-data'], 'dropped.png', { type: 'image/png' });
  const dataTransfer = {
    types: ['Files'],
    files: [image],
    dropEffect: 'none',
  };

  expect(composerBox).not.toBeNull();
  fireEvent.dragEnter(composerBox!, { dataTransfer });
  expect(composerBox).toHaveClass('is-dragging-files');

  fireEvent.drop(composerBox!, { dataTransfer });

  await waitFor(() => {
    expect(screen.getByRole('img', { name: 'dropped.png' })).toBeVisible();
  });
  expect(composerBox).not.toHaveClass('is-dragging-files');
});

test('opens a composer image preview before sending the message', async () => {
  const { container } = renderComposer();
  const composerBox = container.querySelector('.composer-box');
  const image = new File(['image-data'], 'pasted.png', { type: 'image/png' });
  const dataTransfer = {
    types: ['Files'],
    files: [image],
    dropEffect: 'none',
  };

  fireEvent.drop(composerBox!, { dataTransfer });

  const thumbnail = await screen.findByRole('button', { name: '打开原图: pasted.png' });
  fireEvent.click(thumbnail);

  expect(screen.getByRole('dialog', { name: 'pasted.png' })).toBeInTheDocument();
  expect(screen.getByRole('img', { name: 'pasted.png' })).toBeInTheDocument();
});

test('stopping a send keeps the draft from being submitted during the state change', () => {
  const onSend = vi.fn();
  const onStop = vi.fn();
  function ControlledComposer() {
    const [isSending, setIsSending] = useState(true);
    return (
      <ChatComposer
        {...getComposerDefaults()}
        isSending={isSending}
        onSend={onSend}
        onStop={() => {
          onStop();
          setIsSending(false);
        }}
      />
    );
  }

  render(
    <I18nProvider>
      <FeedbackProvider>
        <ControlledComposer />
      </FeedbackProvider>
    </I18nProvider>,
  );
  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '这段内容应该保留' } });

  fireEvent.click(screen.getByRole('button', { name: '停止' }));

  expect(onStop).toHaveBeenCalledOnce();
  expect(onSend).not.toHaveBeenCalled();
  expect(input).toHaveValue('这段内容应该保留');
});

test('queues Enter submissions while a run is active', () => {
  const onSend = vi.fn();
  renderComposer({ isSending: true, onSend });
  const input = screen.getByRole('textbox', { name: '消息' });

  fireEvent.change(input, { target: { value: '排队的下一条消息' } });
  expect(screen.getByRole('button', { name: '排队发送' })).toBeInTheDocument();
  fireEvent.keyDown(input, { key: 'Enter' });

  expect(onSend).toHaveBeenCalledWith('排队的下一条消息', [], []);
});

test('adds shortcut instructions and metadata when sending', () => {
  const onSend = vi.fn();
  renderComposer({
    onSend,
    shortcutItems: [
      { kind: 'skill', id: 'research', name: 'research', label: 'research' },
      { kind: 'builtin_tool', id: 'web_search', name: '网页搜索', label: '网页搜索' },
    ],
  });
  fireEvent.click(screen.getByRole('button', { name: '快捷命令与工具' }));
  fireEvent.click(screen.getByRole('menuitem', { name: /research/ }));
  expect(screen.queryByRole('menu')).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: '快捷命令与工具' }));
  expect(screen.getByRole('menuitem', { name: /research/ })).toBeDisabled();
  expect(screen.getByRole('menuitem', { name: /research/ })).toHaveClass('is-selected');
  fireEvent.click(screen.getByRole('menuitem', { name: /网页搜索/ }));

  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '查资料' } });
  fireEvent.keyDown(input, { key: 'Enter' });

  expect(onSend).toHaveBeenCalledWith(
    '请优先帮我使用「research」技能。\n请优先帮我使用「网页搜索」工具。\n\n查资料',
    [],
    [
      { kind: 'skill', id: 'research', name: 'research' },
      { kind: 'builtin_tool', id: 'web_search', name: '网页搜索' },
    ],
  );
});

test('continues the selected T3 task without duplicating its shortcut in the text field', async () => {
  const ref = createRef<ChatComposerHandle>();
  const onSend = vi.fn();
  const job = {
    id: 'job', agent_id: 'a', conversation_id: 'c', message_id: 'm', thread_id: 'thread',
    title: '调整评分设置', task: '调整评分设置', project: { id: 'demo', title: 'Demo' },
    selection: { instanceId: 'codex', model: 'model' }, runtime_mode: 'approval-required',
    requests: [], status: 'completed', revision: 1, created_at: '', updated_at: '', notified: false,
  };
  const { container } = renderComposer({
    ref, onSend, codingJobs: [{ ...job, id: 'other', title: '另一项任务' }, job],
    codingConfig: { enabled: true, runtime_mode: 'approval-required', allow_full_access: false, timeout_seconds: 60 },
  });
  await act(async () => ref.current?.continueCoding(job));
  expect(await screen.findByText(job.title)).toBeVisible();
  expect(container.querySelector('.composer-shortcut-chip')).toBeNull();
  const input = screen.getByRole('textbox', { name: '消息' });
  expect(input).toHaveFocus();
  fireEvent.change(input, { target: { value: '再检查一下' } });
  fireEvent.keyDown(input, { key: 'Enter' });
  expect(onSend).toHaveBeenCalledWith(expect.stringContaining('再检查一下'), [], [
    expect.objectContaining({ id: 't3_code_delegate', coding: { project: 'demo', thread: 'thread' } }),
  ]);
  expect(screen.queryByText(job.title)).toBeNull();
});

test('toggles goal mode from the command menu and sends the goal flag', () => {
  const onSend = vi.fn();
  function GoalComposer() {
    const [goalMode, setGoalMode] = useState(false);
    return (
      <ChatComposer
        {...getComposerDefaults()}
        goalMode={goalMode}
        goalLoopIterations={10000}
        onGoalModeChange={setGoalMode}
        onSend={onSend}
      />
    );
  }

  render(
    <I18nProvider>
      <FeedbackProvider>
        <GoalComposer />
      </FeedbackProvider>
    </I18nProvider>,
  );

  fireEvent.click(screen.getByRole('button', { name: '快捷命令与工具' }));
  const goalCommand = screen.getByRole('menuitemcheckbox', { name: /目标模式/ });
  expect(goalCommand).toHaveTextContent('目标模式（/goal）');
  expect(goalCommand).not.toHaveTextContent('10000');
  fireEvent.click(goalCommand);

  expect(screen.getByText('目标模式 · 最多 10000 次')).toBeInTheDocument();
  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '把项目做完' } });
  fireEvent.keyDown(input, { key: 'Enter' });

  expect(onSend).toHaveBeenCalledWith(
    '把项目做完',
    [],
    [],
    undefined,
    undefined,
    true,
  );
});

test('places intent recognition immediately after image upload and toggles it', () => {
  const onPlanModeChange = vi.fn();
  const { container } = renderComposer({ onPlanModeChange });
  const toggle = screen.getByRole('button', { name: '意图识别' });

  expect(container.querySelector('.composer-controls .composer-add-image')?.nextElementSibling).toBe(toggle);
  fireEvent.click(toggle);
  expect(onPlanModeChange).toHaveBeenCalledWith(true);
});

test('submits a custom answer as a plan-mode turn', () => {
  const onSend = vi.fn();
  renderComposer({ planMode: true, onSend });
  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '我希望使用云端部署' } });
  fireEvent.keyDown(input, { key: 'Enter' });

  expect(onSend).toHaveBeenCalledWith('我希望使用云端部署', [], [], true);
});

test('hides the queue button while the active run has no draft', () => {
  renderComposer({ isSending: true });

  expect(screen.queryByRole('button', { name: '排队发送' })).not.toBeInTheDocument();
});

test('steers the active run with Ctrl+Enter', () => {
  const onSteer = vi.fn();
  renderComposer({ isSending: true, onSteer });
  const input = screen.getByRole('textbox', { name: '消息' });

  fireEvent.change(input, { target: { value: '请把当前方向调整为这个' } });
  fireEvent.keyDown(input, { key: 'Enter', ctrlKey: true });

  expect(onSteer).toHaveBeenCalledWith('请把当前方向调整为这个', []);
});

test('steers the active run with an attached image', async () => {
  const onSteer = vi.fn();
  const { container } = renderComposer({ isSending: true, onSteer });
  const image = new File(['image-data'], 'steer.png', { type: 'image/png' });
  fireEvent.drop(container.querySelector('.composer-box')!, {
    dataTransfer: { types: ['Files'], files: [image], dropEffect: 'none' },
  });
  await screen.findByRole('button', { name: '打开原图: steer.png' });

  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '看看这张图' } });
  fireEvent.keyDown(input, { key: 'Enter', ctrlKey: true });

  expect(onSteer).toHaveBeenCalledTimes(1);
  const [content, attachments] = onSteer.mock.calls[0] as [string, Array<Record<string, unknown>>];
  expect(content).toBe('看看这张图');
  expect(attachments).toHaveLength(1);
  expect(attachments[0]).toMatchObject({
    name: 'steer.png',
    media_type: 'image/png',
    source_type: 'base64',
  });
});

test('steers the active run with an image when no text is typed', async () => {
  const onSteer = vi.fn();
  const { container } = renderComposer({ isSending: true, onSteer });
  const image = new File(['image-data'], 'image-only.png', { type: 'image/png' });
  fireEvent.drop(container.querySelector('.composer-box')!, {
    dataTransfer: { types: ['Files'], files: [image], dropEffect: 'none' },
  });
  await screen.findByRole('button', { name: '打开原图: image-only.png' });

  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.keyDown(input, { key: 'Enter', ctrlKey: true });

  expect(onSteer).toHaveBeenCalledTimes(1);
  const [content, attachments] = onSteer.mock.calls[0] as [string, Array<Record<string, unknown>>];
  expect(content).toBe('');
  expect(attachments).toHaveLength(1);
  expect(attachments[0]).toMatchObject({ name: 'image-only.png' });
});

test('renders queued messages with edit, move, guide, and remove actions', async () => {
  const onRemoveQueuedMessage = vi.fn();
  const onSteerQueuedMessage = vi.fn();
  const onEditQueuedMessage = vi.fn();
  const onMoveQueuedMessage = vi.fn();
  const queuedMessages: QueuedChatMessage[] = [
    { id: 'queued-1', content: '已经在队列中' },
    { id: 'queued-2', content: '第二条消息' },
    {
      id: 'queued-3',
      content: '',
      attachments: [{
        id: 'queued-image',
        name: 'queued.png',
        media_type: 'image/png',
        source_type: 'base64',
        data: 'aW1hZ2U=',
      }],
    },
  ];
  render(
    <I18nProvider>
      <QueuedMessages
        queuedMessages={queuedMessages}
        onEditQueuedMessage={onEditQueuedMessage}
        onMoveQueuedMessage={onMoveQueuedMessage}
        onRemoveQueuedMessage={onRemoveQueuedMessage}
        onSteerQueuedMessage={onSteerQueuedMessage}
      />
    </I18nProvider>,
  );

  expect(screen.getByText('已经在队列中')).toBeInTheDocument();
  expect(screen.getByText('图片消息')).toBeInTheDocument();
  expect(await screen.findByRole('img', { name: 'queued.png' })).toBeInTheDocument();
  fireEvent.click(screen.getAllByRole('button', { name: '修改排队消息' })[0]);
  expect(onEditQueuedMessage).toHaveBeenCalledWith(queuedMessages[0]);

  fireEvent.click(screen.getAllByRole('button', { name: '下移排队消息' })[0]);
  expect(onMoveQueuedMessage).toHaveBeenCalledWith(queuedMessages[0], 'down');
  fireEvent.click(screen.getAllByRole('button', { name: '立即引导' })[0]);
  fireEvent.click(screen.getAllByRole('button', { name: '移除排队消息' })[0]);

  expect(onSteerQueuedMessage).toHaveBeenCalledWith(queuedMessages[0]);
  expect(onRemoveQueuedMessage).toHaveBeenCalledWith(queuedMessages[0]);
});

test('renders WeChat queue entries in the same row UI with guide and remove actions', () => {
  const onRemoveQueuedMessage = vi.fn();
  const onSteerQueuedMessage = vi.fn();
  const queuedMessages: QueuedChatMessage[] = [{
    id: 'weixin:channel:1',
    content: '稍后再处理这条',
    attachmentCount: 2,
    source: 'weixin',
    channelId: 'channel',
    channelKey: '1',
  }];
  render(
    <I18nProvider>
      <QueuedMessages
        queuedMessages={queuedMessages}
        onEditQueuedMessage={vi.fn()}
        onMoveQueuedMessage={vi.fn()}
        onRemoveQueuedMessage={onRemoveQueuedMessage}
        onSteerQueuedMessage={onSteerQueuedMessage}
      />
    </I18nProvider>,
  );

  expect(screen.getByText('稍后再处理这条')).toBeInTheDocument();
  expect(screen.getByLabelText('附件 2 个')).toBeInTheDocument();
  expect(screen.queryByRole('button', { name: '修改排队消息' })).not.toBeInTheDocument();
  expect(screen.queryByRole('button', { name: '上移排队消息' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('button', { name: '立即引导' }));
  fireEvent.click(screen.getByRole('button', { name: '移除排队消息' }));
  expect(onSteerQueuedMessage).toHaveBeenCalledWith(queuedMessages[0]);
  expect(onRemoveQueuedMessage).toHaveBeenCalledWith(queuedMessages[0]);
});

test('selects multiple group members and sends one direct mention batch', () => {
  const onSend = vi.fn();
  const { container } = renderComposer({
    onSend,
    mentionMembers: [
      { id: 'member-stable-id', name: 'Specialist', description: 'Poster and visual specialist', is_builtin: false, avatar_icon: 'bot', avatar_color: '#22c55e', model_provider_id: 'p', model_id: 'm', created_at: '', updated_at: '' },
      { id: 'member-second-id', name: 'Reviewer', description: '', is_builtin: false, avatar_icon: 'star', avatar_color: '#2563eb', model_provider_id: 'p', model_id: 'm', created_at: '', updated_at: '' },
    ],
  });
  const input = screen.getByRole('textbox');
  fireEvent.change(input, { target: { value: '@Spe' } });
  expect(screen.getByText('Poster and visual specialist')).toBeInTheDocument();
  fireEvent.click(screen.getByRole('option', { name: 'Specialist' }));
  fireEvent.change(input, { target: { value: '@' } });
  expect(screen.queryByRole('button', { name: 'Specialist' })).not.toBeInTheDocument();
  fireEvent.click(screen.getByRole('option', { name: 'Reviewer' }));
  expect(container.querySelectorAll('.group-member-mention')).toHaveLength(2);
  expect(screen.queryByText('直接对话，不触发主智能体')).not.toBeInTheDocument();
  fireEvent.change(input, { target: { value: 'Please review this' } });
  fireEvent.submit(container.querySelector('form')!);
  expect(onSend).toHaveBeenCalledWith(
    'Please review this',
    [],
    [],
    false,
    ['member-stable-id', 'member-second-id'],
  );
  expect(screen.queryByText('@Specialist')).not.toBeInTheDocument();
  expect(screen.queryByText('@Reviewer')).not.toBeInTheDocument();
});

test('switching conversations preserves text and attached images without waiting for the text debounce', async () => {
  const firstKey = `draft-roundtrip-${composerTestKey}`;
  const defaults = getComposerDefaults();
  const view = (draftKey: string) => <I18nProvider><FeedbackProvider><ChatComposer {...defaults} draftKey={draftKey} /></FeedbackProvider></I18nProvider>;
  const { container, rerender } = render(view(firstKey));
  await act(async () => {});
  fireEvent.change(screen.getByRole('textbox', { name: '消息' }), { target: { value: 'Keep my reference' } });
  fireEvent.drop(container.querySelector('.composer-box')!, { dataTransfer: { types: ['Files'], files: [new File(['image'], 'reference.png', { type: 'image/png' })], dropEffect: 'none' } });
  await screen.findByRole('button', { name: '打开原图: reference.png' });
  rerender(view(`${firstKey}-other`));
  await act(async () => {});
  rerender(view(firstKey));
  await waitFor(() => expect(screen.getByRole('textbox', { name: '消息' })).toHaveValue('Keep my reference'));
  expect(await screen.findByRole('button', { name: '打开原图: reference.png' })).toBeVisible();
});

test('an IME confirmation never submits a message or accepts a mention', async () => {
  const onSend = vi.fn();
  renderComposer({ onSend, mentionMembers: [{ id: 'member-ime', name: '测试成员', description: '', avatar_icon: 'bot', avatar_color: '#168447', model_provider_id: '', model_id: '', is_builtin: false, created_at: '', updated_at: '' }] });
  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '@' } });
  fireEvent.keyDown(input, { key: 'Enter', isComposing: true, keyCode: 229 });
  expect(input).toHaveValue('@');
  expect(onSend).not.toHaveBeenCalled();
});

test('the ring uses the live model window and labels estimates until measured usage arrives', () => {
  const defaults = getComposerDefaults();
  const { rerender } = renderComposer({
    isSending: true, usage: { ...usage, total_tokens: 136000, context_size: 272000, estimated: true },
  });
  const ring = screen.getByRole('img', { name: /上下文 预估/ });
  expect(screen.getByRole('tooltip')).toHaveTextContent('50%');
  expect(screen.getByRole('tooltip')).toHaveTextContent('预估');
  expect(screen.getByRole('tooltip')).toHaveTextContent('已用 136,000，共 272,000');
  const progress = ring.querySelector('.context-usage-ring__progress')!;
  expect(Number(progress.getAttribute('stroke-dashoffset'))).toBeCloseTo(Number(progress.getAttribute('stroke-dasharray')) / 2);
  rerender(
    <I18nProvider>
      <FeedbackProvider>
        <ChatComposer {...defaults} isSending usage={{ ...usage, total_tokens: 68000, context_size: 272000, estimated: false }} />
      </FeedbackProvider>
    </I18nProvider>,
  );
  expect(screen.getByRole('tooltip')).toHaveTextContent('25%');
  expect(screen.getByRole('tooltip')).not.toHaveTextContent('预估');
});
