import '../../styles/features/tasks.css';
import { type KeyboardEvent, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, ChevronRight, Plus, ListChecks, LoaderCircle, RefreshCw, SearchX, StickyNote, ListFilter, ArrowRight, X } from 'lucide-react';
import type { Agent, AssistantTask, TaskWorkspaceView, ChatChannel, ChatGroup, TaskKind } from '../../types';
import { createTask, listChannels, listGroups, updateTask } from '../../api';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { Button, EmptyState, IconButton, PaneHeader, SearchInput, useFeedback } from '../../components/ui';
import { useTaskList } from './useTaskList';
import { TaskComposer } from './TaskComposer';
import { TaskDetail } from './TaskDetail';
import { setupTask, taskKind, taskNotificationId } from './taskPresentation';
import { kindIcons } from './TaskKindMenu';
import { writeSessionValue } from '../../hooks/useSessionState';
import { QuickNotes } from './QuickNotes';
import { TaskRow } from './TaskRow';

const filterGroups = [
  { kind: 'todo', items: [
    ['todo', 'tasks.allTodos'], ['inbox', 'tasks.viewInbox'], ['done', 'tasks.viewDone'],
  ] },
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
  request?: { view: TaskWorkspaceView };
  onOpenMain: () => void;
  onBackToList: () => void;
  onOpenConversation: (agentId: string, conversationId: string) => void;
}

export function TasksPanel({ agents, request, onOpenMain, onBackToList, onOpenConversation }: TasksPanelProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [view, setView] = useState<TaskWorkspaceView>(request?.view ?? 'todo');
  const [collapsed, setCollapsed] = useState(false);
  const notesOpen = view === 'notes';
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
  const [pending, setPending] = useState<Set<string>>(new Set());
  const pendingRef = useRef(new Set<string>());
  const taskList = useTaskList(view === 'notes' ? null : view, notesOpen ? '' : search);
  const { summary, summaryError, summaryLoaded, tasks, loading, error, hasMore, searching } = taskList;
  const countsReady = summaryLoaded && !summaryError;
  const counts = { ...summary, inbox: summary.open };
  const main = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  const focusTask = useRef('');
  const rows = useRef<HTMLDivElement>(null);

  const refreshGroups = useCallback(async () => {
    try { setGroups(await listGroups()); } catch { /* Agents remain available when groups cannot load. */ }
  }, []);

  useEffect(() => {
    if (!request) return;
    setView(request.view);
    setCollapsed(false);
    setSetup(undefined);
    setSelectedTask(null);
    setSearch('');
  }, [request]);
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

  const group = filterGroups.find(({ items }) => items.some(([key]) => key === view));
  const kind = group?.kind;
  const activeFilter = group?.items.find(([key]) => key === view);
  const aiKind = kind === 'manual' || kind === 'scheduled' ? kind : null;

  const summaryText = countsReady && summary.total > 0 ? t('workspace.taskSummary', {
    added: summary.added_today, done: summary.completed_today,
  }) : undefined;
  const description = kind && activeFilter
    ? (view === kind ? t(`tasks.kindHint.${kind}`) : t(activeFilter[1]))
    : summaryText;
  const createLabel = aiKind ? t('tasks.newTask', { kind: t(`tasks.singular.${aiKind}`) }) : '';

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
    if (notesOpen) setSearch('');
    setView(next.kind);
    setCollapsed(false);
  }

  function selectView(next: TaskWorkspaceView) {
    showList();
    if (notesOpen !== (next === 'notes')) setSearch('');
    setView(next);
    onOpenMain();
  }

  function changeSearch(next: string) {
    showList();
    setSearch(next);
  }

  async function addTask(title: string) {
    try {
      await createTask({ title });
      if (view === 'done') setView('inbox');
      setSearch('');
      await taskList.refreshAll();
      toast.success(t('tasks.created'));
      return true;
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : t('tasks.createFailed'));
      return false;
    }
  }

  async function toggleTodo(task: AssistantTask) {
    if (pendingRef.current.has(String(task.seq))) return;
    pendingRef.current.add(String(task.seq));
    setPending(new Set(pendingRef.current));
    try {
      await updateTask(String(task.seq), { status: task.status === 'done' ? 'open' : 'done' });
      await taskList.refreshAll();
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : t('tasks.saveFailed'));
    } finally {
      pendingRef.current.delete(String(task.seq));
      setPending(new Set(pendingRef.current));
    }
  }

  function startSetup(kind: TaskKind, title: string, original?: AssistantTask) {
    setSetup({ original });
    openTask(setupTask(kind, title, original));
  }

  function finishSetup(saved: AssistantTask) {
    if (!setup?.original && !aiKind) writeSessionValue('task-quick-title', '');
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
    <PanelShell
      className="tasks-panel"
      sidebar={(
        <section className="context-pane task-filter-pane" aria-label={t('tasks.filters')}>
          <PaneHeader title={t('tasks.filters')} leading={(
            <Button className="main-back-button" variant="ghost" onClick={onOpenMain} icon={<ArrowLeft size={17} />}>{t('common.back')}</Button>
          )} />
          <div className="task-filters">
            <form role="search" onSubmit={(event) => { event.preventDefault(); selectView(view); }}>
              <SearchInput placement="content" value={search} onChange={changeSearch} placeholder={t(notesOpen ? 'quickNotes.search' : 'tasks.searchPlaceholder')} />
              {search.trim() && (
                <Button className="task-show-results" type="submit" variant="primary" icon={<ArrowRight size={16} />}>{t('tasks.showResults')}</Button>
              )}
            </form>
            <nav className="task-categories" aria-label={t('tasks.filters')}>
              <button type="button" id="task-category-notes" className={notesOpen ? 'task-category is-active' : 'task-category'}
                aria-pressed={notesOpen} aria-label={t('quickNotes.title')} onKeyDown={navigateFilters} onClick={() => selectView('notes')}>
                <StickyNote size={16} />
                <span>{t('quickNotes.title')}</span>
                {countsReady && summary.quick_notes != null && <span className="task-category-count">{summary.quick_notes}</span>}
              </button>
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
                      <span>{t(`tasks.kind.${key}`)}</span>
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
            </nav>
          </div>
        </section>
      )}
      main={(
        <div className="main-pane config-main tasks-main" ref={main}>
          {notesOpen ? (
            <QuickNotes search={search} onClearSearch={() => changeSearch('')} onBackToList={onBackToList}
              onChanged={() => { main.current?.scrollTo({ top: 0 }); void taskList.refreshSummary(); }} />
          ) : selectedTask ? (
            <TaskDetail
              key={String(selectedTask.seq) + (setup ? '-setup' : '')}
              setup={setup}
              onConvert={(kind, task) => startSetup(kind, task.title, task)}
              onConfigured={finishSetup}
              initialTask={selectedTask}
              agents={agents}
              groups={groups}
              onChanged={taskList.refreshAll}
              onBack={() => { setSelectedTask(setup?.original ?? null); setSetup(undefined); }}
              onOpenConversation={onOpenConversation}
            />
          ) : (
            <section className="tasks-workspace" aria-label={t('tasks.title')}>
              <PaneHeader
                className="tasks-page-header"
                variant="page"
                title={kind ? t(`tasks.kind.${kind}`) : t(view === 'today' ? 'tasks.viewToday' : 'tasks.title')}
                description={description}
                actions={(
                  <>
                    {!aiKind && <IconButton variant="ghost" label={t('tasks.refresh')} disabled={loading} onClick={() => {
                      void taskList.refreshAll();
                      void loadChannels();
                    }}><RefreshCw size={17} className={loading ? 'is-spinning' : ''} /></IconButton>}
                    <IconButton className="task-filter-button" variant="ghost" label={t('tasks.filters')} onClick={onBackToList}><ListFilter size={18} /></IconButton>
                    {aiKind && (
                      <Button className="task-create" variant="primary" icon={<Plus size={16} />} aria-label={createLabel} title={createLabel}
                        onClick={() => startSetup(aiKind, '')}>{createLabel}</Button>
                    )}
                  </>
                )}
              />
              {summaryError ? <div className="page-recovery" role="alert"><span>{summaryError}</span><Button onClick={() => void taskList.refreshAll()}>{t('common.retry')}</Button></div> : null}
              {!aiKind && <TaskComposer onCreate={addTask} onSetup={startSetup} />}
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
                    description={search.trim() ? t('tasks.searchHint') : view === 'all' ? t('workspace.taskEmpty') : undefined}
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
                    pending={pending.has(String(task.seq))}
                    onOpen={() => openTask(task)}
                    onToggle={() => void toggleTodo(task)}
                  />
                ))}</ul> : null}
                {hasMore ? <div className="task-list-more"><Button disabled={loading} onClick={taskList.loadMore}>{t('tasks.loadMore')}</Button></div> : null}
              </div>
            </section>
          )}
        </div>
      )}
    />
  );
}
