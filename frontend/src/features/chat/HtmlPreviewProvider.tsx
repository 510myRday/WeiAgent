import { createContext, useContext, useEffect, useId, useRef, useReducer, useCallback, useMemo, type CSSProperties, type ReactNode } from 'react';
import { Code2, Maximize2, Minimize2, X } from 'lucide-react';
import { createPortal } from 'react-dom';

import { useI18n } from '../../i18n';
import { useFeedback } from '../../components/ui';
import { registerModal } from '../../components/ui/modalStack';

const MAX_MINIMIZED_PREVIEWS = 5;

type HtmlPreview = { id: number; html: string };
type HtmlPreviewContextValue = { openHtmlPreview: (html: string) => void };
const HtmlPreviewContext = createContext<HtmlPreviewContextValue | null>(null);

type PreviewState = { active: HtmlPreview | null; minimized: HtmlPreview[] };
type PreviewAction = { type: 'open' | 'restore'; preview: HtmlPreview } | { type: 'minimize' | 'closeActive' } | { type: 'closeMinimized'; id: number };
function previewReducer(state: PreviewState, action: PreviewAction): PreviewState {
  if (action.type === 'closeActive') return { ...state, active: null };
  if (action.type === 'closeMinimized') return { ...state, minimized: state.minimized.filter((preview) => preview.id !== action.id) };
  if (action.type === 'minimize') return !state.active || state.minimized.length >= MAX_MINIMIZED_PREVIEWS ? state : { active: null, minimized: [...state.minimized, state.active] };
  if (action.type === 'open' || action.type === 'restore') {
    const minimized = state.minimized.filter((preview) => preview.id !== action.preview.id);
    if (state.active && minimized.length < MAX_MINIMIZED_PREVIEWS) minimized.push(state.active);
    return { active: action.preview, minimized };
  }
  return state;
}

export function HtmlPreviewProvider({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const nextIdRef = useRef(1);
  const [{ active: activePreview, minimized: minimizedPreviews }, dispatch] = useReducer(previewReducer, { active: null, minimized: [] });
  const openHtmlPreview = useCallback((html: string) => { dispatch({ type: 'open', preview: { id: nextIdRef.current++, html } }); }, []);
  const value = useMemo(() => ({ openHtmlPreview }), [openHtmlPreview]);
  const closeActive = useCallback(() => dispatch({ type: 'closeActive' }), []);
  const closeMinimized = useCallback((id: number) => dispatch({ type: 'closeMinimized', id }), []);
  function minimizeActivePreview() {
    if (minimizedPreviews.length >= MAX_MINIMIZED_PREVIEWS) { toast.warning(t('chat.htmlPreviewLimit')); return; }
    dispatch({ type: 'minimize' });
  }
  function restorePreview(preview: HtmlPreview) { dispatch({ type: 'restore', preview }); }

  return (
    <HtmlPreviewContext.Provider value={value}>
      {children}
      <HtmlPreviewSurface
        activePreview={activePreview}
        minimizedPreviews={minimizedPreviews}
        onMinimize={minimizeActivePreview}
        onRestore={restorePreview}
        onCloseActive={closeActive}
        onCloseMinimized={closeMinimized}
      />
    </HtmlPreviewContext.Provider>
  );
}

export function useHtmlPreview(): HtmlPreviewContextValue {
  return useContext(HtmlPreviewContext) ?? { openHtmlPreview: () => {} };
}

function HtmlPreviewSurface({
  activePreview,
  minimizedPreviews,
  onMinimize,
  onRestore,
  onCloseActive,
  onCloseMinimized,
}: {
  activePreview: HtmlPreview | null;
  minimizedPreviews: HtmlPreview[];
  onMinimize: () => void;
  onRestore: (preview: HtmlPreview) => void;
  onCloseActive: () => void;
  onCloseMinimized: (id: number) => void;
}) {
  if (!activePreview && minimizedPreviews.length === 0) return null;
  return createPortal(
    <>
      {activePreview ? <ActivePreviewWindow preview={activePreview} onMinimize={onMinimize} onClose={onCloseActive} /> : null}
      {minimizedPreviews.map((preview, index) => (
        <MinimizedPreviewWindow
          key={preview.id}
          preview={preview}
          index={index}
          onRestore={() => onRestore(preview)}
          onClose={() => onCloseMinimized(preview.id)}
        />
      ))}
    </>,
    document.body,
  );
}

function ActivePreviewWindow({ preview, onMinimize, onClose }: { preview: HtmlPreview; onMinimize: () => void; onClose: () => void }) {
  const { t } = useI18n();
  const titleId = useId();
  const windowRef = useRef<HTMLDivElement>(null);
  const layerRef = useRef<HTMLDivElement>(null);
  const previousFocusRef = useRef<HTMLElement | null>(null);

  useEffect(() => {
    previousFocusRef.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    const unregister = layerRef.current ? registerModal(layerRef.current) : () => {};
    const focusFrame = window.requestAnimationFrame(() => windowRef.current?.focus());
    function handleKeyDown(event: KeyboardEvent) {
      if (layerRef.current?.hasAttribute('inert')) return;
      if (event.key === 'Escape') { event.preventDefault(); onClose(); }
      if (event.key !== 'Tab') return;
      const controls = Array.from(windowRef.current?.querySelectorAll<HTMLElement>('button:not(:disabled), iframe') ?? []);
      const first = controls[0];
      const last = controls[controls.length - 1];
      if (event.shiftKey && (document.activeElement === first || document.activeElement === windowRef.current)) { event.preventDefault(); last?.focus(); }
      else if (!event.shiftKey && document.activeElement === last) { event.preventDefault(); first?.focus(); }
    }
    document.addEventListener('keydown', handleKeyDown);
    return () => {
      window.cancelAnimationFrame(focusFrame);
      document.removeEventListener('keydown', handleKeyDown);
      unregister();
      previousFocusRef.current?.focus();
    };
  }, [onClose]);

  return (
    <div ref={layerRef} className="html-preview-layer">
      <button type="button" className="html-preview-backdrop" tabIndex={-1} aria-label={t('chat.closeHtmlPreview')} onClick={onClose} />
      <div ref={windowRef} className="html-preview-window" role="dialog" aria-modal="true" aria-labelledby={titleId} tabIndex={-1}>
        <PreviewWindowHeader titleId={titleId} actionLabel={t('chat.minimizeHtmlPreview')} onAction={onMinimize} onClose={onClose} />
        <PreviewFrame html={preview.html} />
      </div>
    </div>
  );
}

function MinimizedPreviewWindow({ preview, index, onRestore, onClose }: { preview: HtmlPreview; index: number; onRestore: () => void; onClose: () => void }) {
  const { t } = useI18n();
  return (
    <div className="html-preview-window is-minimized" style={{ '--html-preview-index': index } as CSSProperties} role="dialog" aria-label={t('chat.htmlPreview')}>
      <PreviewWindowHeader actionLabel={t('chat.restoreHtmlPreview')} onAction={onRestore} onClose={onClose} minimized />
      <PreviewFrame html={preview.html} />
    </div>
  );
}

function PreviewWindowHeader({ titleId, actionLabel, onAction, onClose, minimized = false }: { titleId?: string; actionLabel: string; onAction: () => void; onClose: () => void; minimized?: boolean }) {
  const { t } = useI18n();
  return (
    <header className="html-preview-window__header">
      <div className="html-preview-window__title">
        <span className="html-preview-window__icon"><Code2 size={16} /></span>
        <strong id={titleId}>{t('chat.htmlPreview')}</strong>
      </div>
      <div className="html-preview-window__actions">
        <button className="html-preview-window__action" type="button" onClick={onAction} aria-label={actionLabel} title={actionLabel}>
          {minimized ? <Maximize2 size={16} /> : <Minimize2 size={16} />}
        </button>
        <button className="html-preview-window__action" type="button" onClick={onClose} aria-label={t('chat.closeHtmlPreview')} title={t('chat.closeHtmlPreview')}>
          <X size={17} />
        </button>
      </div>
    </header>
  );
}

function PreviewFrame({ html }: { html: string }) {
  const { t } = useI18n();
  return <iframe className="html-preview-frame" title={t('chat.htmlPreviewFrame')} srcDoc={html} sandbox="allow-forms allow-modals allow-popups allow-scripts" referrerPolicy="no-referrer" />;
}
