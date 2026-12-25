import type { QuickNote } from '../types';
import { request } from './client';

type NoteInput = Pick<QuickNote, 'title' | 'content'>;
const path = '/api/quick-notes';

export function listQuickNotes(search: string, offset: number, limit: number): Promise<QuickNote[]> {
  const query = new URLSearchParams({ search, offset: String(offset), limit: String(limit) });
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
