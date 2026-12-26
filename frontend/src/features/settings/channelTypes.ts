import type { ChatChannel, FeishuOptions } from '../../types';

// Available integrations drive both the picker and the grouped channel list.
// Keep unsupported integrations out of the picker until they can be connected.
export const CHANNEL_TYPES = [
  {
    kind: 'weixin',
    label: 'channels.wechatName',
    description: 'channels.wechatDescription',
    iconSrc: '/channels/wechat.svg',
  },
  {
    kind: 'feishu',
    label: 'channels.feishuName',
    description: 'channels.feishuDescription',
    iconSrc: '/channels/feishu.svg',
  },
] as const satisfies ReadonlyArray<{
  kind: ChatChannel['kind'];
  label: string;
  description: string;
  iconSrc: string;
}>;

export function channelName(channel: ChatChannel, t: (key: string) => string) {
  const type = CHANNEL_TYPES.find((entry) => entry.kind === channel.kind);
  return type ? `${t(type.label)} · ${channel.name}` : channel.name;
}

export function feishuChatLabel(options: FeishuOptions, id: string) {
  const label = options.chat_labels?.[id]?.trim();
  return label ? `${label} (${id})` : id;
}

export function feishuNotificationTarget(options: FeishuOptions, t: (key: string) => string) {
  const target = options.notifications ? options.notification_target ?? 'owner' : 'off';
  const label = t(`channels.access.${target}`);
  return target === 'groups' || target === 'both'
    ? [label, ...options.notification_chats.map((id) => feishuChatLabel(options, id))].join(' · ')
    : label;
}
