import '../../styles/features/tasks.css';
import { useCallback, useEffect, useRef, useState } from 'react';
import { ArrowLeft, Check, CircleDashed, Clock3, ListChecks, LoaderCircle, RefreshCw, SearchX, Settings2 } from 'lucide-react';
import type { Agent, AssistantTask, AssistantTaskView, ChatGroup } from '../../types';
import { createTask, listGroups, updateTask } from '../../api';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import { Button, EmptyState, IconButton, PaneHeader, SearchInput, Tabs, useFeedback } from '../../components/ui';
import { useNow } from '../../hooks/useNow';
import { useTaskList } from './useTaskList';
import { TaskComposer } from './TaskComposer';
import { TaskDetail } from './TaskDetail';
import { TaskRow } from './TaskRow';
import { TaskSettings } from './TaskSettings';

interface TasksPanelProps {
  agents: Agent[];
  initialView?: AssistantTaskView;
  onOpenMain: () => void;
  onBackToList: () => void;
  onOpenConversation: (agentId: string, conversationId: string) => void;
  onManageChannels?: () => void;
}

export function TasksPanel({ agents, initialView = 'all', onOpenMain, onBackToList, onOpenConversation, onManageChannels }: TasksPanelProps) {
  const { t } = useI18n();
  const { toast } = useFeedback();
  const [view, setView] = useState(initialView);
  const [search, setSearch] = useState('');
  const [selectedTask, setSelectedTask] = useState<AssistantTask | null>(null);
  const [groups, setGroups] = useState<ChatGroup[]>([]);
  const [pending, setPending] = useState<Set<string>>(new Set());
  const pendingRef = useRef(new Set<string>());
  const taskList = useTaskList(view, search);
  const now = useNow();
  const { summary, summaryError, summaryLoaded, tasks, loading, error, hasMore, searching } = taskList;
  const countsReady = summaryLoaded && !summaryError;
  const main = useRef<HTMLDivElement>(null);
  const listScroll = useRef(0);
  const focusTask = useRef('');
  const rows = useRef<HTMLDivElement>(null);

  const refreshGroups = useCallback(async () => {
    try { setGroups(await listGroups()); } catch { /* Agents remain available when groups cannot load. */ }
  }, []);

  useEffect(() => { setView(initialView); }, [initialView]);
  useEffect(() => { void refreshGroups(); }, [refreshGroups]);
  useEffect(() => {
    if (selectedTask) main.current?.scrollTo({ top: 0 });
    else {
      main.current?.scrollTo({ top: listScroll.current });
      const row = [...(rows.current?.querySelectorAll<HTMLElement>('[data-task-seq]') ?? [])].find((element) => element.dataset.taskSeq === focusTask.current);
      row?.querySelector<HTMLButtonElement>('.task-row-open')?.focus({ preventScroll: true });
    }
  }, [selectedTask]);

  const tabItems = [
    { key: 'all' as const, label: t('tasks.viewAll'), icon: <ListChecks size={16} />, count: countsReady ? summary.total : undefined, panelId: 'tasks-list-content' },
    { key: 'today' as const, label: t('tasks.viewToday'), icon: <Clock3 size={16} />, count: countsReady ? summary.today : undefined, panelId: 'tasks-list-content' },
    { key: 'inbox' as const, label: t('tasks.viewInbox'), icon: <CircleDashed size={16} />, count: countsReady ? summary.open : undefined, panelId: 'tasks-list-content' },
    { key: 'done' as const, label: t('tasks.viewDone'), icon: <Check size={16} />, count: countsReady ? summary.done : undefined, panelId: 'tasks-list-content' },
  ];

  async function addTask(title: string) {
    try {
      await createTask({ title });
      if (view === 'done') setView('all');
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
      await updateTask(String(task.seq), { status: task.status === 'done' ? 'open' : 'done' });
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
        <section className="context-pane task-settings-pane" aria-label={t('tasks.settings.title')}>
          <PaneHeader title={t('tasks.settings.title')} leading={(
            <Button className="main-back-button" variant="ghost" onClick={onOpenMain} icon={<ArrowLeft size={17} />}>{t('common.back')}</Button>
          )} />
          <TaskSettings onManageChannels={onManageChannels} />
        </section>
      )}
      main={(
        <div className="main-pane config-main tasks-main" ref={main}>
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
                title={t('tasks.title')}
                description={countsReady && summary.total > 0 ? t('workspace.taskSummary', {
                  done: summary.completed_today, due: summary.due_today, late: summary.overdue,
                }) : undefined}
                actions={(
                  <>
                    <IconButton variant="ghost" label={t('tasks.refresh')} disabled={loading} onClick={() => void taskList.refreshAll()}><RefreshCw size={17} className={loading ? 'is-spinning' : ''} /></IconButton>
                    <IconButton className="task-settings-button" variant="ghost" label={t('tasks.settings.title')} onClick={onBackToList}><Settings2 size={18} /></IconButton>
                  </>
                )}
              />
              {summaryError ? <div className="page-recovery" role="alert"><span>{summaryError}</span><Button onClick={() => void taskList.refreshAll()}>{t('common.retry')}</Button></div> : null}
              <TaskComposer onCreate={addTask} />
              <div className="task-toolbar">
                <Tabs className="task-view-tabs" idPrefix="tasks-list" label={t('tasks.title')} value={view} onChange={setView} items={tabItems} />
                <SearchInput placement="content" value={search} onChange={setSearch} placeholder={t('tasks.searchPlaceholder')} />
              </div>
              <div id="tasks-list-content" className="task-list-surface" ref={rows} role="tabpanel" aria-labelledby={`tasks-list-tab-${view}`} aria-busy={loading || searching}>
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
                  <TaskRow key={String(task.seq)} task={task} agents={agents} groups={groups} now={now} pending={pending.has(String(task.seq))} onOpen={() => openTask(task)} onToggle={() => void toggleTask(task)} />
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
