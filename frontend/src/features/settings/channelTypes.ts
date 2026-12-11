import type { ChatChannel } from '../../types';

// Available integrations drive both the picker and the grouped channel list.
// Keep unsupported integrations out of the picker until they can be connected.
export const CHANNEL_TYPES = [
  {
    kind: 'weixin',
    label: 'channels.wechatName',
    description: 'channels.wechatDescription',
    iconSrc: '/channels/wechat.svg',
  },
] as const satisfies ReadonlyArray<{
  kind: ChatChannel['kind'];
  label: string;
  description: string;
  iconSrc: string;
}>;
