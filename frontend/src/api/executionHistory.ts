import { request } from './client';

export function listExecutions<T>(path: string, limit: number, before?: string): Promise<T[]> {
  const query = new URLSearchParams({ limit: String(limit) });
  if (before) query.set('before', before);
  return request(`${path}?${query}`);
}
