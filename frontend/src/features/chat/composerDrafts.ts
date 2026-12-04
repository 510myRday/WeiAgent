import type { ChatShortcutAction, GenerationMode, ImageAttachment } from '../../types';

export type ComposerDraft = {
  attachments: ImageAttachment[];
  mentions: string[];
  shortcuts: ChatShortcutAction[];
  generationMode: GenerationMode;
  planMode: boolean;
};

let database: Promise<IDBDatabase | null> | undefined;
const fallback = new Map<string, ComposerDraft>();
const pending = new Map<string, Promise<void>>();

function openDatabase(): Promise<IDBDatabase | null> {
  if (!database) database = new Promise((resolve) => {
    if (typeof indexedDB === 'undefined') { resolve(null); return; }
    const request = indexedDB.open('weiagent-composer-drafts', 1);
    request.onupgradeneeded = () => { request.result.createObjectStore('drafts'); };
    request.onsuccess = () => {
      const db = request.result;
      db.onversionchange = () => { db.close(); database = undefined; };
      resolve(db);
    };
    request.onerror = () => { resolve(null); };
    request.onblocked = () => { resolve(null); };
  });
  return database;
}

export async function readComposerDraft(key: string): Promise<ComposerDraft | null> {
  await pending.get(key);
  const db = await openDatabase();
  if (!db) return fallback.get(key) ?? null;
  return new Promise((resolve) => {
    const request = db.transaction('drafts').objectStore('drafts').get(key);
    request.onsuccess = () => { resolve(request.result ?? null); };
    request.onerror = () => { resolve(null); };
  });
}

/** Attachments live on disk; ordinary typing never clones their image data. */
export function writeComposerDraft(key: string, value: ComposerDraft | null): Promise<void> {
  const previous = pending.get(key);
  const operation = (async () => {
    await previous?.catch(() => undefined);
    const db = await openDatabase();
    if (!db) {
      if (!value) { fallback.delete(key); return; }
      // Privacy-restricted browsers can still switch between a bounded set of drafts.
      let size = 0;
      for (const [otherKey, draft] of fallback) {
        if (otherKey !== key) for (const image of draft.attachments) if (image.source_type === 'base64') size += image.data.length * 2;
      }
      for (const image of value.attachments) if (image.source_type === 'base64') size += image.data.length * 2;
      if (size > 96 * 1024 * 1024 || (fallback.size >= 32 && !fallback.has(key))) throw new Error('Draft storage unavailable');
      fallback.set(key, value);
      return;
    }
    await new Promise<void>((resolve, reject) => {
      const transaction = db.transaction('drafts', 'readwrite');
      const store = transaction.objectStore('drafts');
      if (value) store.put(value, key); else store.delete(key);
      transaction.oncomplete = () => { resolve(); };
      transaction.onerror = () => { reject(transaction.error); };
      transaction.onabort = () => { reject(transaction.error); };
    });
  })();
  pending.set(key, operation);
  void operation.finally(() => { if (pending.get(key) === operation) pending.delete(key); }).catch(() => undefined);
  return operation;
}
