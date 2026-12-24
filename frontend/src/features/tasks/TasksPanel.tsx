import '../../styles/features/tasks.css';
import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { ArrowLeft, CalendarClock, Check, CircleDashed, ListChecks, LoaderCircle, RefreshCw, SearchX, ListFilter, ArrowRight, X } from 'lucide-react';
import type { Agent, AssistantTask, AssistantTaskView, ChatChannel, ChatGroup } from '../../types';
import { createTask, listChannels, listGroups, updateTask } from '../../api';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { Button, EmptyState, IconButton, PaneHeader, SearchInput, Tabs, useFeedback } from '../../components/ui';
import { useTaskList } from './useTaskList';
import { TaskComposer } from './TaskComposer';
import { TaskDetail } from './TaskDetail';
import { TaskRow } from './TaskRow';

interface TasksPanelProps {
  agents: Agent[];
  request?: { view: AssistantTaskView };
  onOpenMain: () => void;
  onBackToList: () => void;
  onOpenConversation: (agentId: string, conversationId: string) => void;
}

export function TasksPanel({ agents, request, onOpenMain, onBackToList, onOpenConversation }: TasksPanelProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [view, setView] = useState<AssistantTaskView>(request?.view ?? 'all');
  const [search, setSearch] = useState('');
  const [selectedTask, setSelectedTask] = useState<AssistantTask | null>(null);
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [channels, setChannels] = useState<ChatChannel[] | null>(null);
  const channelNames = useMemo(() => channels && new Map(channels.map(({ id, name }) => [id, name])), [channels]);
  const loadChannels = useCallback(async () => {
    try { setChannels(await listChannels()); }
    catch { toast.error(t('tasks.loadFailed')); }
  }, [t, toast]);
  const [pending, setPending] = useState<Set<string>>(new Set());
  const pendingRef = useRef(new Set<string>());
  const taskList = useTaskList(view, search);
  const { summary, summaryError, summaryLoaded, tasks, loading, error, hasMore, searching } = taskList;
  const countsReady = summaryLoaded && !summaryError;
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
    setSelectedTask(null);
    setSearch('');
  }, [request]);
  useEffect(() => { void refreshGroups(); }, [refreshGroups]);
  useEffect(() => { void loadChannels(); }, [loadChannels]);
  useEffect(() => {
    if (selectedTask) main.current?.scrollTo({ top: 0 });
    else {
      main.current?.scrollTo({ top: listScroll.current });
      const row = [...(rows.current?.querySelectorAll<HTMLElement>('[data-task-seq]') ?? [])].find((element) => element.dataset.taskSeq === focusTask.current);
      row?.querySelector<HTMLButtonElement>('.task-row-open')?.focus({ preventScroll: true });
    }
  }, [selectedTask]);

  const selectedTab = view === 'today' ? 'all' : view;
  const tabItems = [
    { key: 'all' as const, label: t('tasks.viewAll'), icon: <ListChecks size={16} />, count: countsReady ? summary.total : undefined, panelId: 'tasks-list-content' },
    { key: 'automatic' as const, label: t('tasks.plan.automatic'), icon: <CalendarClock size={16} />, count: countsReady ? summary.automatic : undefined, panelId: 'tasks-list-content' },
    { key: 'inbox' as const, label: t('tasks.viewInbox'), icon: <CircleDashed size={16} />, count: countsReady ? summary.open : undefined, panelId: 'tasks-list-content' },
    { key: 'done' as const, label: t('tasks.viewDone'), icon: <Check size={16} />, count: countsReady ? summary.done : undefined, panelId: 'tasks-list-content' },
  ];

  function showList() {
    focusTask.current = '';
    listScroll.current = 0;
    setSelectedTask(null);
    main.current?.scrollTo({ top: 0 });
  }

  function selectView(next: AssistantTaskView) {
    showList();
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
      if (view === 'done' || view === 'automatic') setView('all');
      setSearch('');
      await taskList.refreshAll();
      toast.success(t('tasks.created'));
      return true;
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : t('tasks.createFailed'));
      return false;
    }
  }

  async function toggleTask(task: AssistantTask) {
    if (pendingRef.current.has(String(task.seq))) return;
    pendingRef.current.add(String(task.seq));
    setPending(new Set(pendingRef.current));
    try {
      const recurring = task.schedule && task.schedule.rule.kind !== 'once' && task.status === 'open';
      await updateTask(String(task.seq), recurring ? { complete_occurrence: true } : { status: task.status === 'done' ? 'open' : 'done' });
      if (recurring) toast.success(t('tasks.plan.advanced'));
      await taskList.refreshAll();
    } catch (cause) {
      toast.error(cause instanceof Error ? cause.message : t('tasks.saveFailed'));
    } finally {
      pendingRef.current.delete(String(task.seq));
      setPending(new Set(pendingRef.current));
    }
  }

  function openTask(task: AssistantTask) {
    listScroll.current = main.current?.scrollTop ?? 0;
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
              <SearchInput placement="content" value={search} onChange={changeSearch} placeholder={t('tasks.searchPlaceholder')} />
              {search.trim() && (
                <Button className="task-show-results" type="submit" variant="primary" icon={<ArrowRight size={16} />}>{t('tasks.showResults')}</Button>
              )}
            </form>
            <Tabs className="task-view-tabs" orientation="vertical" idPrefix="tasks-list" label={t('tasks.filters')}
              value={selectedTab} onChange={selectView} items={tabItems} />
          </div>
        </section>
      )}
      main={(
        <div className="main-pane config-main tasks-main" ref={main} id="tasks-list-content"
          role="tabpanel" aria-labelledby={`tasks-list-tab-${selectedTab}`}>
          {selectedTask ? (
            <TaskDetail
              key={selectedTask.seq}
              initialTask={selectedTask}
              agents={agents}
              groups={groups}
              onChanged={taskList.refreshAll}
              onBack={() => setSelectedTask(null)}
              onOpenConversation={onOpenConversation}
            />
          ) : (
            <section className="tasks-workspace" aria-label={t('tasks.title')}>
              <PaneHeader
                className="tasks-page-header"
                variant="page"
                title={view === 'all' ? t('tasks.title') : view === 'today' ? t('tasks.viewToday') : tabItems.find((item) => item.key === view)?.label}
                description={countsReady && summary.total > 0 ? t('workspace.taskSummary', {
                  added: summary.added_today, done: summary.completed_today,
                }) : undefined}
                actions={(
                  <>
                    <IconButton variant="ghost" label={t('tasks.refresh')} disabled={loading} onClick={() => {
                      void taskList.refreshAll();
                      void loadChannels();
                    }}><RefreshCw size={17} className={loading ? 'is-spinning' : ''} /></IconButton>
                    <IconButton className="task-filter-button" variant="ghost" label={t('tasks.filters')} onClick={onBackToList}><ListFilter size={18} /></IconButton>
                  </>
                )}
              />
              {summaryError ? <div className="page-recovery" role="alert"><span>{summaryError}</span><Button onClick={() => void taskList.refreshAll()}>{t('common.retry')}</Button></div> : null}
              <TaskComposer onCreate={addTask} />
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
                    title={search.trim() ? t('tasks.noSearchResults') : view === 'automatic' ? t('tasks.plan.empty') : t(`tasks.empty.${view}`)}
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
                    notificationChannel={task.schedule?.notify_channel_id && channelNames
                      ? channelNames.get(task.schedule.notify_channel_id) ?? t('scheduling.unavailableChannel')
                      : undefined}
                    pending={pending.has(String(task.seq))}
                    onOpen={() => openTask(task)}
                    onToggle={() => void toggleTask(task)}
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
