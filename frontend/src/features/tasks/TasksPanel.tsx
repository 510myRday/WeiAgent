import '../../styles/tasks.css';
import { type KeyboardEvent, type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, ChevronRight, Plus, ListChecks, LoaderCircle, SearchX, NotebookPen, ListFilter, ArrowRight, X } from 'lucide-react';
import type { Agent, AssistantTask, TaskWorkspaceView, MemoGroups, ChatChannel, ChatGroup, TaskKind } from '../../types';
import { listChannels, listGroups, listMemoGroups, reorderMemoGroups } from '../../api';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { Button, EmptyState, IconButton, PaneHeader, SearchInput, useFeedback } from '../../components/ui';
import { useTaskList } from './useTaskList';
import { MemoFilters } from './MemoFilters';
import { TaskDetail } from './TaskDetail';
import { setupTask, taskKind, taskNotificationId } from './taskPresentation';
import { kindIcons } from './TaskKindMenu';
import { QuickNotes } from './QuickNotes';
import { TaskRow } from './TaskRow';

const filterGroups = [
  { kind: 'manual', items: [
    ['manual', 'tasks.allManual'], ['manual_with_runs', 'tasks.withRuns'], ['manual_without_runs', 'tasks.withoutRuns'],
  ] },
  { kind: 'scheduled', items: [
    ['scheduled', 'tasks.allScheduled'], ['automatic', 'tasks.enabled'], ['paused', 'tasks.paused'], ['ended', 'tasks.ended'],
  ] },
] as const;

function navigateFilters(event: KeyboardEvent<HTMLButtonElement>) {
  if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
  const nav = event.currentTarget.closest('nav');
  if (!nav) return;
  const buttons = [...nav.querySelectorAll('button')].filter((button) => !button.closest('[hidden]'));
  const index = buttons.indexOf(event.currentTarget);
  const step = event.key === 'ArrowDown' ? 1 : -1;
  event.preventDefault();
  buttons[(index + step + buttons.length) % buttons.length].focus();
}

interface TasksPanelProps {
  agents: Agent[];
  view: TaskWorkspaceView;
  onViewChange: (view: TaskWorkspaceView) => void;
  onOpenMain: () => void;
  onBackToList: () => void;
  onOpenConversation: (agentId: string, conversationId: string) => void;
}

function useMemoCatalog() {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [memoFilter, setMemoFilter] = useState('');
  const [catalog, setCatalog] = useState<MemoGroups>({ groups: [], ungrouped: 0 });
  const [catalogError, setCatalogError] = useState(false);
  const [savingOrder, setSavingOrder] = useState(false);
  const catalogRequest = useRef(0);
  const refreshCatalog = useCallback(async () => {
    const version = ++catalogRequest.current;
    try {
      const next = await listMemoGroups();
      if (version !== catalogRequest.current) return;
      setCatalog(next);
      setCatalogError(false);
      setMemoFilter(current => current === 'ungrouped' || next.groups.some(g => g.id === current) ? current : '');
    } catch {
      if (version === catalogRequest.current) setCatalogError(true);
    }
  }, []);
  async function saveOrder(groups: MemoGroups['groups']) {
    if (savingOrder) return;
    const version = ++catalogRequest.current;
    setSavingOrder(true);
    setCatalog({ ...catalog, groups });
    try {
      await reorderMemoGroups(groups.map(group => group.id));
      if (version !== catalogRequest.current) void refreshCatalog();
    } catch {
      if (version === catalogRequest.current) setCatalog(catalog);
      toast.error(t('quickNotes.orderError'));
      void refreshCatalog();
    } finally {
      setSavingOrder(false);
    }
  }
  useEffect(() => {
    const invalidate = () => { catalogRequest.current += 1; };
    void refreshCatalog();
    window.addEventListener('focus', refreshCatalog);
    return () => { invalidate(); window.removeEventListener('focus', refreshCatalog); };
  }, [refreshCatalog]);
  return { catalog, catalogError, refreshCatalog, memoFilter, setMemoFilter, saveOrder, savingOrder };
}

function FilterShell({ filtersLabel, placeholder, search, onSearch, onSubmit, onOpenMain, main, content, children }: {
  filtersLabel: string;
  placeholder: string;
  search: string;
  onSearch: (value: string) => void;
  onSubmit: () => void;
  onOpenMain: () => void;
  main: React.RefObject<HTMLDivElement>;
  content: ReactNode;
  children: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <PanelShell
      className="tasks-panel"
      sidebar={(
        <section className="context-pane task-filter-pane" aria-label={filtersLabel}>
          <PaneHeader title={filtersLabel} leading={(
            <Button className="main-back-button" variant="ghost" onClick={onOpenMain} icon={<ArrowLeft size={17} />}>{t('common.back')}</Button>
          )} />
          <div className="task-filters">
            <form role="search" onSubmit={(event) => { event.preventDefault(); onSubmit(); }}>
              <SearchInput placement="content" value={search} onChange={onSearch} placeholder={placeholder} />
              {search.trim() && (
                <Button className="task-show-results" type="submit" variant="primary" icon={<ArrowRight size={16} />}>{t('tasks.showResults')}</Button>
              )}
            </form>
            <nav className="task-categories" aria-label={filtersLabel}>
              {children}
            </nav>
          </div>
        </section>
      )}
      main={<div className="main-pane config-main tasks-main" ref={main}>{content}</div>}
    />
  );
}

export function MemosPanel({ onOpenMain, onBackToList }: TasksPanelProps) {
  const { t } = useI18n();
  const memo = useMemoCatalog();
  const total = memo.catalog.groups.reduce((count, group) => count + group.count, memo.catalog.ungrouped);
  const [collapsed, setCollapsed] = useState(false);
  const [search, setSearch] = useState('');
  const main = useRef<HTMLDivElement>(null);

  return (
    <FilterShell filtersLabel={t('quickNotes.filters')} placeholder={t('quickNotes.search')}
      search={search} onSearch={setSearch} onSubmit={onOpenMain} onOpenMain={onOpenMain} main={main}
      content={(
        <QuickNotes search={search} onClearSearch={() => setSearch('')} onBackToList={onBackToList}
          catalog={memo.catalog} filter={memo.memoFilter} catalogError={memo.catalogError} onRefresh={memo.refreshCatalog}
          onChanged={(filter) => {
            if (filter !== undefined) { memo.setMemoFilter(filter); setSearch(''); setCollapsed(false); }
            main.current?.scrollTo({ top: 0 });
            void memo.refreshCatalog();
          }} />
      )}>
      <button type="button" id="task-category-notes" className="task-category is-active"
        aria-expanded={!collapsed} aria-controls="task-filters-notes" aria-label={t('quickNotes.title')}
        onKeyDown={navigateFilters} onClick={() => setCollapsed(!collapsed)}>
        <NotebookPen size={16} />
        <span>{t('quickNotes.title')}</span>
        {collapsed && !memo.catalogError && <span className="task-category-count">{total}</span>}
        <ChevronRight className="task-category-chevron" size={15} />
      </button>
      <MemoFilters hidden={collapsed} catalog={memo.catalog} filter={memo.memoFilter}
        onOrder={memo.saveOrder} savingOrder={memo.savingOrder}
        onKeyDown={navigateFilters} onSelect={(filter) => {
          memo.setMemoFilter(filter);
          setCollapsed(false);
          onOpenMain();
        }} />
    </FilterShell>
  );
}

export function TasksPanel({ agents, view: requestedView, onViewChange: setView, onOpenMain, onBackToList, onOpenConversation }: TasksPanelProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const filtersLabel = t('tasks.filters');
  const [collapsed, setCollapsed] = useState(false);
  const group = filterGroups.find(({ items }) => items.some(([key]) => key === requestedView)) ?? filterGroups[0];
  const activeFilter = group.items.find(([key]) => key === requestedView) ?? group.items[0];
  const view = activeFilter[0];
  const [search, setSearch] = useState('');
  const [selectedTask, setSelectedTask] = useState<AssistantTask | null>(null);
  const [setup, setSetup] = useState<{ original?: AssistantTask }>();
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [channels, setChannels] = useState<ChatChannel[] | null>(null);
  const channelNames = useMemo(() => channels && new Map(channels.map(({ id, name }) => [id, name])), [channels]);
  const loadChannels = useCallback(async () => {
    try { setChannels(await listChannels()); }
    catch { toast.error(t('tasks.loadFailed')); }
  }, [t, toast]);
  const taskList = useTaskList(view, search);
  const { summary, summaryError, summaryLoaded, tasks, loading, error, hasMore, searching } = taskList;
  const countsReady = summaryLoaded && !summaryError;
  const counts = summary;
  const main = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  const focusTask = useRef('');
  const rows = useRef<HTMLDivElement>(null);

  const refreshGroups = useCallback(async () => {
    try { setGroups(await listGroups()); } catch { /* Agents remain available when groups cannot load. */ }
  }, []);

  useEffect(() => { void refreshGroups(); }, [refreshGroups]);
  useEffect(() => { void loadChannels(); }, [loadChannels]);
  useEffect(() => {
    if (selectedTask) {
      main.current?.scrollTo({ top: 0 });
    } else {
      main.current?.scrollTo({ top: listScroll.current });
      const row = [...(rows.current?.querySelectorAll<HTMLElement>('[data-task-seq]') ?? [])].find((element) => element.dataset.taskSeq === focusTask.current);
      row?.querySelector<HTMLButtonElement>('.task-row-open')?.focus({ preventScroll: true });
    }
  }, [selectedTask]);

  const kind = group.kind;
  const title = t(`quickNotes.${kind}`);
  const description = view !== kind ? t(activeFilter[1]) : t(`tasks.kindHint.${kind}`);
  const createLabel = t('tasks.newTask', { kind: t(`tasks.singular.${kind}`) });

  function notificationChannel(task: AssistantTask) {
    const id = taskNotificationId(task);
    if (!id || !channelNames) return undefined;
    return channelNames.get(id) ?? t('scheduling.unavailableChannel');
  }

  function showList() {
    focusTask.current = '';
    listScroll.current = 0;
    setSetup(undefined);
    setSelectedTask(null);
    main.current?.scrollTo({ top: 0 });
  }

  function toggleGroup(next: (typeof filterGroups)[number]) {
    if (next.kind === kind) {
      setCollapsed(!collapsed);
      return;
    }
    showList();
    setView(next.kind);
    setCollapsed(false);
  }

  function selectView(next: TaskWorkspaceView) {
    showList();
    setView(next);
    onOpenMain();
  }

  function changeSearch(next: string) {
    showList();
    setSearch(next);
  }

  function startSetup(kind: TaskKind, title: string, original?: AssistantTask) {
    setSetup({ original });
    openTask(setupTask(kind, title, original));
  }

  function finishSetup(saved: AssistantTask) {
    setSetup(undefined);
    setSelectedTask(saved);
    setSearch('');
    setView(taskKind(saved));
    setCollapsed(false);
    focusTask.current = String(saved.seq);
    void taskList.refreshAll();
  }

  function openTask(task: AssistantTask) {
    if (!selectedTask) listScroll.current = main.current?.scrollTop ?? 0;
    focusTask.current = String(task.seq);
    void refreshGroups();
    setSelectedTask(task);
    onOpenMain();
  }

  return (
    <FilterShell filtersLabel={filtersLabel} placeholder={t('tasks.searchPlaceholder')}
      search={search} onSearch={changeSearch} onSubmit={() => selectView(view)} onOpenMain={onOpenMain} main={main}
      content={selectedTask ? (
        <TaskDetail
          key={String(selectedTask.seq) + (setup ? '-setup' : '')}
          setup={setup}
          onConvert={(nextKind, task) => startSetup(nextKind, task.title, task)}
          onConfigured={finishSetup}
          initialTask={selectedTask}
          agents={agents}
          groups={groups}
          onChanged={taskList.refreshAll}
          onBack={() => { setSelectedTask(setup?.original ?? null); setSetup(undefined); }}
          onOpenConversation={onOpenConversation}
        />
      ) : (
        <section className="tasks-workspace" aria-label={title}>
          <PaneHeader
            className="tasks-page-header"
            variant="page"
            title={title}
            description={description}
            actions={(
              <>
                <IconButton className="task-filter-button" variant="ghost" label={filtersLabel} onClick={onBackToList}><ListFilter size={18} /></IconButton>
                <Button className="task-create" variant="primary" icon={<Plus size={16} />} aria-label={createLabel} title={createLabel}
                  onClick={() => startSetup(kind, '')}>{createLabel}</Button>
              </>
            )}
          />
          {summaryError ? <div className="page-recovery" role="alert"><span>{summaryError}</span><Button onClick={() => void taskList.refreshAll()}>{t('common.retry')}</Button></div> : null}
          {search.trim() && (
            <button className="task-active-search" type="button" onClick={() => changeSearch('')}
              aria-label={t('workspace.clearSearch', { field: search.trim() })}>
              <span>{search.trim()}</span><X size={14} />
            </button>
          )}
          <div className="task-list-surface" ref={rows} aria-busy={loading || searching}>
            {loading && tasks.length === 0 && !error ? <div className="task-list-loading" role="status"><LoaderCircle className="is-spinning" size={19} />{t('sidebar.loading')}</div> : null}
            {error ? <div className="page-recovery" role="alert"><span>{error}</span><Button onClick={() => void taskList.refresh()}>{t('common.retry')}</Button></div> : null}
            {!loading && !searching && !error && tasks.length === 0 ? (
              <EmptyState
                icon={search.trim() ? <SearchX size={26} /> : <ListChecks size={26} />}
                title={search.trim() ? t('tasks.noSearchResults') : t(`tasks.empty.${view}`)}
                description={search.trim() ? t('tasks.searchHint') : undefined}
                action={search.trim() ? <Button onClick={() => setSearch('')}>{t('tasks.clearSearch')}</Button> : undefined}
              />
            ) : null}
            {tasks.length ? <ul className="task-rows">{tasks.map((task) => (
              <TaskRow
                key={String(task.seq)}
                task={task}
                agents={agents}
                groups={groups}
                notificationChannel={notificationChannel(task)}
                onOpen={() => openTask(task)}
              />
            ))}</ul> : null}
            {hasMore ? <div className="task-list-more"><Button disabled={loading} onClick={taskList.loadMore}>{t('tasks.loadMore')}</Button></div> : null}
          </div>
        </section>
      )}>
      {filterGroups.map((category) => {
        const { kind: key, items } = category;
        const Icon = kindIcons[key];
        const active = key === kind;
        const expanded = active && !collapsed;
        return (
          <div key={key}>
            <button type="button" className={active ? 'task-category is-active' : 'task-category'}
              id={`task-category-${key}`} aria-expanded={expanded} aria-controls={`task-filters-${key}`}
              onKeyDown={navigateFilters} onClick={() => toggleGroup(category)}>
              <Icon size={16} />
              <span>{t(`quickNotes.${key}`)}</span>
              {!expanded && countsReady && counts[key] != null && (
                <span className="task-category-count">{counts[key]}</span>
              )}
              <ChevronRight className="task-category-chevron" size={15} />
            </button>
            <div className="task-subfilters" role="group" aria-labelledby={`task-category-${key}`}
              id={`task-filters-${key}`} hidden={!expanded}>
              {items.map(([value, label]) => {
                const count = expanded && countsReady ? counts[value] : undefined;
                const countId = `task-count-${value}`;
                return (
                  <button type="button" key={value} aria-pressed={view === value}
                    aria-label={t(label)} aria-describedby={count != null ? countId : undefined}
                    onKeyDown={navigateFilters} onClick={() => selectView(value)}>
                    {t(label)}
                    {count != null && <span className="task-category-count" id={countId}>{count}</span>}
                  </button>
                );
              })}
            </div>
          </div>
        );
      })}
    </FilterShell>
  );
}
