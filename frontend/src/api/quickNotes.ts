import type { QuickNote, MemoGroup, MemoGroups } from '../types';
import { request } from './client';

type NoteInput = Pick<QuickNote, 'title' | 'content' | 'group_id'>;
const path = '/api/quick-notes';

export function listQuickNotes(search: string, offset: number, limit: number, group = ''): Promise<QuickNote[]> {
  const query = new URLSearchParams({ search, offset: String(offset), limit: String(limit) });
  if (group === 'ungrouped') query.set('ungrouped', 'true');
  else if (group) query.set('group_id', group);
  return request(`${path}?${query}`);
}

export function readQuickNote(id: string): Promise<QuickNote> {
  return request(`${path}/${encodeURIComponent(id)}`);
}

export function saveQuickNote(input: NoteInput, original?: QuickNote): Promise<QuickNote> {
  const target = original ? `${path}/${encodeURIComponent(original.id)}?version=${original.version}` : path;
  return request(target, { method: original ? 'PUT' : 'POST', body: JSON.stringify(input) });
}

export function deleteQuickNote(note: QuickNote): Promise<void> {
  return request(`${path}/${encodeURIComponent(note.id)}?version=${note.version}`, { method: 'DELETE' });
}

export function listMemoGroups(): Promise<MemoGroups> {
  return request(`${path}/groups`);
}

export function reorderMemoGroups(ids: string[]): Promise<void> {
  return request(`${path}/groups/order`, { method: 'PUT', body: JSON.stringify({ ids }) });
}

export function saveMemoGroup(name: string, id?: string): Promise<MemoGroup> {
  return request(id ? `${path}/groups/${encodeURIComponent(id)}` : `${path}/groups`, {
    method: id ? 'PUT' : 'POST', body: JSON.stringify({ name }),
  });
}

export function deleteMemoGroup(id: string): Promise<void> {
  return request(`${path}/groups/${encodeURIComponent(id)}`, { method: 'DELETE' });
}
