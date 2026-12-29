import { request } from './client';

export type ChatGptStatus = {
  signed_in: boolean;
  pending: boolean;
  exchanging?: boolean;
  email: string | null;
  error: string | null;
};

export type ChatGptModel = {
  slug: string;
  display_name: string;
  context_size: number | null;
  multimodal: boolean;
  thinking: boolean;
};

function endpoint(id: string) {
  return `/api/model-providers/${encodeURIComponent(id)}/chatgpt`;
}

export const chatGpt = {
  status: (id: string) => request<ChatGptStatus>(endpoint(id)),
  login: (id: string) => request<{ url: string }>(endpoint(id), { method: 'POST' }),
  callback: (id: string, url: string) => request<void>(endpoint(id) + '/callback', {
    method: 'POST', body: JSON.stringify({ url }),
  }),
  cancel: (id: string) => request<void>(endpoint(id) + '/cancel', { method: 'POST' }),
  logout: (id: string) => request<{ revoked: boolean }>(endpoint(id), { method: 'DELETE' }),
  catalog: (id: string, signal: AbortSignal) => request<ChatGptModel[]>(endpoint(id) + '/catalog', { signal }, undefined, 50000),
};
