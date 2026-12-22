// These keys predate the shared session-state prefix. Keep them compatible.
function key(scopeId: string, conversationId: string) {
  return `weiagent:plan-mode:${scopeId}:${conversationId || 'new'}`;
}

export function readPlanMode(scopeId: string, conversationId: string) {
  try {
    const current = key(scopeId, conversationId);
    // Pending interactions are derived from messages since the storage migration.
    sessionStorage.removeItem(`${current}:interaction-dismissed`);
    sessionStorage.removeItem(`${current}:submitted-answer`);
    const draft = key(scopeId, '');
    const stored = sessionStorage.getItem(current) === '1';
    if (!stored && conversationId && sessionStorage.getItem(draft) === '1') {
      sessionStorage.setItem(current, '1');
      sessionStorage.removeItem(draft);
      return true;
    }
    return stored;
  } catch {
    return false;
  }
}

export function writePlanMode(scopeId: string, conversationId: string, enabled: boolean) {
  try {
    const current = key(scopeId, conversationId);
    if (enabled) sessionStorage.setItem(current, '1');
    else sessionStorage.removeItem(current);
  } catch {
    // A restricted browser can still use in-memory plan mode.
  }
}
