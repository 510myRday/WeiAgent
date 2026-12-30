import { useI18n } from '../i18n';
import type { ToolArguments } from '../types';
import { isRecord } from '../utils/isRecord';

type Preview = { path: string; kind: string; diff: string; truncated: boolean };

function array(value: unknown): unknown[] {
  if (typeof value === 'string') {
    try {
      value = JSON.parse(value);
    } catch {
      return [];
    }
  }
  return Array.isArray(value) ? value : isRecord(value) ? [value] : [];
}

// Before approval only show text supplied by the caller. Never read a file
// just to populate a permission prompt.
function requested(args: ToolArguments, all: string, overwrite: string): Preview[] {
  const operations = [...array(args.operations), ...array(args.files)];
  if (args.path) operations.push(args);
  let remaining = 22000;
  return operations.filter(isRecord).map((op) => {
    const kind = String(op.type ?? (op.edits ? 'edit' : ''));
    const path = kind === 'move' || kind === 'rename'
      ? `${op.from ?? op.from_path ?? op.fromPath} → ${op.to ?? op.to_path ?? op.toPath}`
      : String(op.path ?? '');
    let diff = '';
    let truncated = false;
    const append = (prefix: string, text: unknown) => {
      if (typeof text !== 'string' || !text) return;
      const part = text.slice(0, remaining).replace(/\r?\n$/, '').split(/\r?\n/).map((line) => prefix + line + '\n').join('');
      if (part.length > remaining || text.length > remaining) truncated = true;
      diff += part.slice(0, remaining);
      remaining = Math.max(0, remaining - part.length);
    };
    if (op.overwrite === true) append('@@ ', overwrite);
    append('+', op.content);
    for (const edit of array(op.edits).filter(isRecord)) {
      const line = edit.start_line ?? edit.startLine;
      if (edit.replace_all || edit.replaceAll) append('@@ ', all);
      else if (typeof line === 'number') append('@@ ', String(line));
      append('-', edit.old_string ?? edit.oldString);
      append('+', edit.new_string ?? edit.newString);
    }
    return { path, kind, diff, truncated };
  });
}

export default function FileEditDiff({ args, result }: { args?: ToolArguments; result?: unknown }) {
  const { t } = useI18n();
  const data = isRecord(result) ? result : {};
  const entries = args
    ? requested(args, t('toolCard.diffAll'), t('toolCard.diffOverwrite'))
    : array(data.diffs).filter((item): item is Preview => isRecord(item)
      && typeof item.path === 'string' && typeof item.diff === 'string' && typeof item.kind === 'string');
  if (!entries.length && !data.omitted) return null;
  return (
    <div className="tool-card__output-shell">
      <div className="tool-card__output-heading">{t(args ? 'toolCard.diffRequest' : 'toolCard.diffResult')}</div>
      <div className="tool-card__output tool-card__diff">
        {entries.map(({ path, kind, diff, truncated }, index) => (
          <div key={index}>
            <strong>{kind} · {path}</strong>
            {diff && diff.replace(/\n$/, '').split('\n').map((line, i) => {
              const tone = line.startsWith('+') ? 'add' : line.startsWith('-') ? 'remove' : line.startsWith('@@') ? 'hunk' : 'context';
              return <span className={`tool-card__diff-${tone}`} key={i}>{line}</span>;
            })}
            {truncated && <span>{t('toolCard.diffTruncated')}</span>}
          </div>
        ))}
        {typeof data.omitted === 'number' && data.omitted > 0 && <span>{t('toolCard.diffOmitted', { count: data.omitted })}</span>}
      </div>
    </div>
  );
}
