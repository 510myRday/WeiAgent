import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import { beforeEach, expect, test, vi } from 'vitest';
import { useState, type ComponentProps } from 'react';

import { FeedbackProvider } from '../../components/ui';
import { I18nProvider } from '../../i18n';
import { CUSTOM_IMAGE_SIZE } from '../../components/ImageSizeControl';
import { ChatComposer, QueuedMessages, type QueuedChatMessage } from './ChatComposer';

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
    supportsImageGeneration: false,
    generationMode: 'chat',
    imageOptions: {},
    isSavingImageOptions: false,
    supportsThinking: true,
    thinkingLevel: 'medium',
    usage,
    contextSize: 128000,
    onImageOptionsChange: vi.fn(),
    onThinkingLevelChange: vi.fn(),
    onUnsupportedImage: vi.fn(),
    onSend: vi.fn(),
    onSteer: vi.fn(),
    onStop: vi.fn(),
  };
}

test('locks image mode on and hides streaming configuration for an image provider', () => {
  renderComposer({
    inputLabel: '图片提示词',
    placeholder: '描述你想生成的画面，可添加参考图进行图生图',
    supportsImages: false,
    supportsImageGeneration: true,
    generationMode: 'image',
  });

  const imageMode = screen.getByRole('button', { name: '图片模式' });
  expect(imageMode).toHaveAttribute('aria-pressed', 'true');
  expect(imageMode).toBeDisabled();

  expect(screen.queryByRole('switch', { name: '流式' })).not.toBeInTheDocument();
  expect(screen.getByRole('textbox', { name: '图片提示词' })).toHaveAttribute(
    'placeholder',
    '描述你想生成的画面，可添加参考图进行图生图',
  );
});

test('shows the thinking prefix beside the brain icon', () => {
  renderComposer();

  expect(screen.getByRole('button', { name: '思考' })).toHaveTextContent('思考·中');
});

test('shows and updates persisted image settings for an image provider', () => {
  const onImageOptionsChange = vi.fn();
  renderComposer({
    supportsImageGeneration: true,
    generationMode: 'image',
    imageOptions: { size: '1024x1024', quality: 'high', n: 2 },
    onImageOptionsChange,
  });

  expect(screen.getByRole('combobox', { name: '尺寸' })).toHaveValue('1024x1024');
  expect(screen.getByRole('combobox', { name: '质量' })).toHaveValue('high');
  expect(screen.getByRole('combobox', { name: '数量' })).toHaveValue('2');

  fireEvent.change(screen.getByRole('combobox', { name: '质量' }), {
    target: { value: 'medium' },
  });
  expect(onImageOptionsChange).toHaveBeenCalledWith({ quality: 'medium' });
});

test('accepts a custom image size in the size control and persists valid dimensions', () => {
  const onImageOptionsChange = vi.fn();
  renderComposer({
    supportsImageGeneration: true,
    generationMode: 'image',
    imageOptions: { size: '1024x1024' },
    onImageOptionsChange,
  });

  const size = screen.getByRole('combobox', { name: '尺寸' });
  fireEvent.change(size, { target: { value: CUSTOM_IMAGE_SIZE } });
  const dialog = screen.getByRole('dialog', { name: '自定义尺寸' });
  const customSize = within(dialog).getByRole('textbox', { name: '像素尺寸' });
  fireEvent.change(customSize, { target: { value: '2048x1536' } });
  fireEvent.click(within(dialog).getByRole('button', { name: '确认' }));

  expect(onImageOptionsChange).toHaveBeenLastCalledWith({ size: '2048x1536' });
  expect(screen.queryByRole('dialog', { name: '自定义尺寸' })).not.toBeInTheDocument();
});

test('accepts a custom aspect ratio in the size control', () => {
  const onImageOptionsChange = vi.fn();
  renderComposer({
    supportsImageGeneration: true,
    generationMode: 'image',
    onImageOptionsChange,
  });

  const size = screen.getByRole('combobox', { name: '尺寸' });
  fireEvent.change(size, { target: { value: CUSTOM_IMAGE_SIZE } });
  const dialog = screen.getByRole('dialog', { name: '自定义尺寸' });
  fireEvent.click(within(dialog).getByRole('tab', { name: '宽高比' }));
  const customRatio = within(dialog).getByRole('textbox', { name: '宽高比' });
  fireEvent.change(customRatio, { target: { value: '5:4' } });
  fireEvent.click(within(dialog).getByRole('button', { name: '确认' }));

  expect(onImageOptionsChange).toHaveBeenLastCalledWith({ size: '5:4' });
});

test('keeps no-value and custom entries in the native image size select', () => {
  const onImageOptionsChange = vi.fn();
  renderComposer({
    supportsImageGeneration: true,
    generationMode: 'image',
    imageOptions: { size: '1024x1024' },
    onImageOptionsChange,
  });

  const size = screen.getByRole('combobox', { name: '尺寸' });
  expect(within(size).getByRole('option', { name: '无' })).toBeInTheDocument();
  expect(within(size).getByRole('option', { name: '自定义' })).toBeInTheDocument();

  fireEvent.change(size, { target: { value: '' } });
  expect(onImageOptionsChange).toHaveBeenLastCalledWith({ size: undefined });
});

test('shows common aspect ratio presets in the image size select', () => {
  renderComposer({
    supportsImageGeneration: true,
    generationMode: 'image',
  });

  const size = screen.getByRole('combobox', { name: '尺寸' });
  for (const ratio of ['1:1', '3:4', '4:3', '16:9', '9:16']) {
    expect(within(size).getByRole('option', { name: ratio })).toBeInTheDocument();
  }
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

  expect(onSend).toHaveBeenCalledWith('排队的下一条消息', [], 'chat', []);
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
    'chat',
    [
      { kind: 'skill', id: 'research', name: 'research' },
      { kind: 'builtin_tool', id: 'web_search', name: '网页搜索' },
    ],
  );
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
    'chat',
    [],
    undefined,
    undefined,
    true,
  );
});

test('offers plan mode below a divider and marks plan turns when sending', () => {
  const onPlanModeChange = vi.fn();
  const onSend = vi.fn();
  renderComposer({ onPlanModeChange, onSend });

  fireEvent.click(screen.getByRole('button', { name: '意图识别' }));
  expect(onPlanModeChange).toHaveBeenCalledWith(true);
});

test('submits a custom answer as a plan-mode turn', () => {
  const onSend = vi.fn();
  renderComposer({ planMode: true, onSend });
  const input = screen.getByRole('textbox', { name: '消息' });
  fireEvent.change(input, { target: { value: '我希望使用云端部署' } });
  fireEvent.keyDown(input, { key: 'Enter' });

  expect(onSend).toHaveBeenCalledWith('我希望使用云端部署', [], 'chat', [], true);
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

test('queues instead of steering while an image run is active', () => {
  const onSend = vi.fn();
  const onSteer = vi.fn();
  renderComposer({
    isSending: true,
    supportsImageGeneration: true,
    generationMode: 'image',
    onSend,
    onSteer,
  });
  const input = screen.getByRole('textbox', { name: '消息' });

  fireEvent.change(input, { target: { value: '再画一张' } });
  fireEvent.keyDown(input, { key: 'Enter', ctrlKey: true });

  expect(onSteer).not.toHaveBeenCalled();
  expect(onSend).toHaveBeenCalledWith('再画一张', [], 'image', []);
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
    'chat',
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
