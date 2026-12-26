import type { ChatChannel, ChatChannelPayload, ChannelConnectOptions, FeishuOptions } from '../types';
import { request } from './client';

export function listChannels(): Promise<ChatChannel[]> {
  return request('/api/channels');
}

export function saveChannel(payload: ChatChannelPayload, id?: string): Promise<ChatChannel> {
  return request(id ? `/api/channels/${encodeURIComponent(id)}` : '/api/channels', {
    method: id ? 'PUT' : 'POST', body: JSON.stringify(payload),
  });
}

export function deleteChannel(id: string): Promise<void> {
  return request(`/api/channels/${encodeURIComponent(id)}`, { method: 'DELETE' });
}

export function connectChannel(
  id: string,
  options: ChannelConnectOptions = {},
): Promise<ChatChannel> {
  return request(`/api/channels/${encodeURIComponent(id)}/login`, { method: 'POST', body: JSON.stringify(options) }, undefined, 45000);
}

export function connectFeishu(id: string, appId: string, secret: string, options: FeishuOptions): Promise<ChatChannel> {
  return request(`/api/channels/${encodeURIComponent(id)}/feishu/connect`, {
    method: 'POST', body: JSON.stringify({ app_id: appId, app_secret: secret, options }),
  }, undefined, 65000);
}

export function pairFeishu(id: string): Promise<{ code: string; expires_at: number }> {
  return request(`/api/channels/${encodeURIComponent(id)}/feishu/pair`, { method: 'POST' });
}

export function disconnectChannel(id: string): Promise<void> {
  return request(`/api/channels/${encodeURIComponent(id)}/disconnect`, { method: 'POST' });
}

export function submitChannelPin(id: string, pin: string): Promise<void> {
  return request(`/api/channels/${encodeURIComponent(id)}/pin`, { method: 'POST', body: JSON.stringify({ pin }) });
}

export function retryChannelMessages(id: string): Promise<void> {
  return request(`/api/channels/${encodeURIComponent(id)}/retry`, { method: 'POST' });
}

export function steerChannelQueuedMessage(
  channelId: string,
  key: string,
): Promise<ChatChannel> {
  return request(`/api/channels/${encodeURIComponent(channelId)}/inbound/${encodeURIComponent(key)}/steer`, { method: 'POST' });
}

export function removeChannelQueuedMessage(
  channelId: string,
  key: string,
): Promise<ChatChannel> {
  return request(`/api/channels/${encodeURIComponent(channelId)}/inbound/${encodeURIComponent(key)}`, { method: 'DELETE' });
}
