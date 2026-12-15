import { useCallback, useEffect, useMemo, useState } from 'react';
import {
  Check,
  Circle,
  Clock3,
  ListTodo,
  Plus,
  Settings2,
  Sparkles,
} from 'lucide-react';

import type {
  Agent,
  AssistantTask,
  AssistantTaskRun,
  AssistantTaskSettings,
  AssistantTaskSummary,
  AssistantTaskView,
  UpdateTaskPayload,
  UpdateTaskSettingsPayload,
} from '../../types';
import {
  cancelTaskRun,
  createTask,
  deleteTask,
  listTaskRuns,
  listTasks,
  readTask,
  readTaskSettings,
  runTask,
  taskSummary,
  updateTask,
  updateTaskSettings,
} from '../../api';
import { useI18n } from '../../i18n';
import { PanelShell } from '../../components/layout';
import {
  Button,
  EmptyState,
  IconButton,
  ListItem,
  PaneHeader,
  SearchInput,
  Tabs,
  useFeedback,
} from '../../components/ui';
import { usePolling } from '../../hooks/usePolling';
import { TaskDetail } from './TaskDetail';
import { TaskSettings } from './TaskSettings';

interface TasksPanelProps {
  agents: Agent[];
  initialView?: AssistantTaskView;
  onOpenMain: () => void;
  onBackToList: () => void;
  onOpenConversation: (agentId: string, conversationId: string) => void;
  onOpenSettingsChange?: (open: boolean) => void;
}

type TaskTab = AssistantTaskView;

function formatTaskTime(value: string | null, locale: string): string {
  if (!value) return '';
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return '';
  return new Intl.DateTimeFormat(locale === 'zh' ? 'zh-CN' : 'en-US', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  }).format(date);
}

const EMPTY_SUMMARY: AssistantTaskSummary = {
  open: 0,
  doing: 0,
  overdue: 0,
  due_today: 0,
  added_today: 0,
  completed_today: 0,
  next_due_at: null,
};

export function TasksPanel({
  agents,
  initialView = 'inbox',
  onOpenMain,
  onBackToList,
  onOpenConversation,
}: TasksPanelProps) {
  const { t, locale } = useI18n();
  const { toast, confirm } = useFeedback();
  const [view, setView] = useState<TaskTab>(initialView);
  const [search, setSearch] = useState('');
  const [tasks, setTasks] = useState<AssistantTask[]>([]);
  const [summary, setSummary] = useState<AssistantTaskSummary>(EMPTY_SUMMARY);
  const [selectedId, setSelectedId] = useState('');
  const [selectedTask, setSelectedTask] = useState<AssistantTask | null>(null);
  const [runs, setRuns] = useState<AssistantTaskRun[]>([]);
  const [settings, setSettings] = useState<AssistantTaskSettings | null>(null);
  const [showSettings, setShowSettings] = useState(false);
  const [settingsLoading, setSettingsLoading] = useState(false);
  const [settingsLoadAttempt, setSettingsLoadAttempt] = useState(0);
  const [quickTitle, setQuickTitle] = useState('');
  const [loading, setLoading] = useState(true);
  const [runsLoading, setRunsLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [listError, setListError] = useState('');
  const [detailError, setDetailError] = useState('');
  const [settingsError, setSettingsError] = useState('');

  useEffect(() => setView(initialView), [initialView]);

  const loadList = useCallback(async () => {
    try {
      const [items, nextSummary] = await Promise.all([
        listTasks({ view, search: search.trim() || undefined, limit: 200 }),
        taskSummary(),
      ]);
      setTasks(items);
      setSummary(nextSummary);
      setListError('');
    } catch (error) {
      setListError(error instanceof Error ? error.message : t('tasks.loadFailed'));
    } finally {
      setLoading(false);
    }
  }, [search, t, view]);

  useEffect(() => {
    const timer = window.setTimeout(() => void loadList(), 180);
    return () => window.clearTimeout(timer);
  }, [loadList]);
  usePolling(loadList, 20_000);

  const refreshSelected = useCallback(async () => {
    if (!selectedId) {
      setSelectedTask(null);
      setRuns([]);
      return;
    }
    try {
      const [task, nextRuns] = await Promise.all([readTask(selectedId), listTaskRuns(selectedId)]);
      setSelectedTask(task);
      setRuns(nextRuns);
      setDetailError('');
    } catch (error) {
      setDetailError(error instanceof Error ? error.message : t('tasks.loadFailed'));
    } finally {
      setRunsLoading(false);
    }
  }, [selectedId, t]);

  useEffect(() => {
    setRunsLoading(Boolean(selectedId));
    setDetailError('');
    void refreshSelected();
  }, [refreshSelected, selectedId]);
  usePolling(refreshSelected, 6_000, Boolean(selectedId));

  useEffect(() => {
    if (!showSettings) return;
    let cancelled = false;
    setSettings(null);
    setSettingsError('');
    setSettingsLoading(true);
    readTaskSettings()
      .then((value) => { if (!cancelled) setSettings(value); })
      .catch((error: unknown) => {
        if (!cancelled) setSettingsError(error instanceof Error ? error.message : t('tasks.loadFailed'));
      })
      .finally(() => { if (!cancelled) setSettingsLoading(false); });
    return () => { cancelled = true; };
  }, [settingsLoadAttempt, showSettings, t]);

  const completedToday = summary.completed_today;
  const openCount = summary.open + summary.doing;
  const running = runs.some((run) => run.status === 'running');

  const tabItems = useMemo(() => [
    { key: 'today' as const, label: t('tasks.viewToday'), icon: <Clock3 size={16} />, count: summary.due_today + summary.overdue, panelId: 'tasks-list-content' },
    { key: 'inbox' as const, label: t('tasks.viewInbox'), icon: <ListTodo size={16} />, count: openCount, panelId: 'tasks-list-content' },
    { key: 'done' as const, label: t('tasks.viewDone'), icon: <Check size={16} />, count: completedToday, panelId: 'tasks-list-content' },
    { key: 'all' as const, label: t('tasks.viewAll'), icon: <Sparkles size={16} />, panelId: 'tasks-list-content' },
  ], [completedToday, openCount, summary.due_today, summary.overdue, t]);

  async function handleCreate() {
    const title = quickTitle.trim();
    if (!title || busy) return;
    setBusy(true);
    try {
      const task = await createTask({ title });
      setQuickTitle('');
      setSelectedId(task.id);
      setSelectedTask(task);
      onOpenMain();
      await loadList();
      toast.success(t('tasks.created'));
    } catch (error) {
      toast.error(error instanceof Error ? error.message : t('tasks.createFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function handleSave(payload: UpdateTaskPayload) {
    if (!selectedTask || busy) return;
    setBusy(true);
    try {
      const updated = await updateTask(selectedTask.id, payload);
      setSelectedTask(updated);
      setDetailError('');
      await loadList();
    } catch (error) {
      setDetailError(error instanceof Error ? error.message : t('tasks.saveFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function handleStatus(status: 'open' | 'done') {
    if (!selectedTask || busy) return;
    setBusy(true);
    try {
      const updated = await updateTask(selectedTask.id, { status });
      setSelectedTask(updated);
      await loadList();
    } catch (error) {
      setDetailError(error instanceof Error ? error.message : t('tasks.saveFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function handleRun(agentId: string | undefined) {
    if (!selectedTask || busy) return;
    setBusy(true);
    try {
      await runTask(selectedTask.id, agentId ? { agent_id: agentId } : {});
      toast.success(t('tasks.runStarted'));
      await refreshSelected();
      await loadList();
    } catch (error) {
      setDetailError(error instanceof Error ? error.message : t('tasks.runFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function handleCancelRun(run: AssistantTaskRun) {
    if (!selectedTask || busy) return;
    setBusy(true);
    try {
      await cancelTaskRun(selectedTask.id, run.id);
      toast.success(t('tasks.runCancelled'));
      await refreshSelected();
      await loadList();
    } catch (error) {
      setDetailError(error instanceof Error ? error.message : t('tasks.cancelFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function handleDelete() {
    if (!selectedTask || busy) return;
    const confirmed = await confirm({
      title: t('tasks.deleteTitle'),
      message: t('tasks.deleteConfirm', { title: selectedTask.title }),
      confirmLabel: t('common.delete'),
      tone: 'danger',
    });
    if (!confirmed) return;
    setBusy(true);
    try {
      await deleteTask(selectedTask.id);
      setSelectedId('');
      setSelectedTask(null);
      setRuns([]);
      await loadList();
    } catch (error) {
      setDetailError(error instanceof Error ? error.message : t('tasks.deleteFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function handleSettingsSave(payload: UpdateTaskSettingsPayload) {
    setBusy(true);
    try {
      const saved = await updateTaskSettings(payload);
      setSettings(saved);
      setSettingsError('');
      toast.success(t('tasks.settings.saved'));
    } catch (error) {
      setSettingsError(error instanceof Error ? error.message : t('tasks.settings.saveFailed'));
    } finally {
      setBusy(false);
    }
  }

  function selectTask(task: AssistantTask) {
    setShowSettings(false);
    setSelectedId(task.id);
    setSelectedTask(task);
    onOpenMain();
  }

  return (
    <PanelShell
      className="tasks-panel"
      sidebar={(
        <section className="context-pane tasks-list-pane" aria-label={t('tasks.title')}>
          <PaneHeader
            title={t('tasks.title')}
            description={t('tasks.description')}
            actions={(
              <IconButton variant="ghost" type="button" label={t('tasks.settings.title')} onClick={() => { setShowSettings(true); onOpenMain(); }}>
                <Settings2 size={18} />
              </IconButton>
            )}
          />
          <form className="task-quick-add" onSubmit={(event) => { event.preventDefault(); void handleCreate(); }}>
            <input
              value={quickTitle}
              placeholder={t('tasks.quickAddPlaceholder')}
              aria-label={t('tasks.quickAddPlaceholder')}
              disabled={busy}
              onChange={(event) => setQuickTitle(event.target.value)}
            />
            <IconButton variant="ghost" type="submit" label={t('tasks.add')} disabled={!quickTitle.trim() || busy}>
              <Plus size={18} />
            </IconButton>
          </form>
          <div className="task-list-tools">
            <SearchInput value={search} onChange={setSearch} placeholder={t('tasks.searchPlaceholder')} />
          </div>
          <div className="task-summary-strip">
            <span><strong>{openCount}</strong>{t('tasks.summary.open')}</span>
            <span className={summary.overdue > 0 ? 'is-warning' : ''}><strong>{summary.overdue}</strong>{t('tasks.summary.overdue')}</span>
            <span><strong>{summary.completed_today}</strong>{t('tasks.summary.completedToday')}</span>
          </div>
          <Tabs idPrefix="tasks-list" className="task-view-tabs" label={t('tasks.title')} value={view} onChange={setView} items={tabItems} />
          <div className="task-items" id="tasks-list-content" role="tabpanel" aria-labelledby={`tasks-list-tab-${view}`}>
            {loading ? <p role="status">{t('sidebar.loading')}</p> : null}
            {listError ? (
              <div className="page-recovery" role="alert">
                <span>{listError}</span>
                <Button onClick={() => void loadList()}>{t('common.retry')}</Button>
              </div>
            ) : null}
            {!loading && !listError && tasks.length === 0 ? (
              <EmptyState icon={<ListTodo size={22} />} title={t(`tasks.empty.${view}`)} description={t('tasks.quickAddPlaceholder')} />
            ) : null}
            {tasks.map((task) => {
              const subtitleParts = [t(`tasks.status.${task.status}`)];
              if (task.due_at) subtitleParts.push(formatTaskTime(task.due_at, locale));
              return (
                <ListItem
                  key={task.id}
                  active={task.id === selectedId && !showSettings}
                  onClick={() => selectTask(task)}
                  title={task.title}
                  subtitle={subtitleParts.join(' · ')}
                  leading={<span className={`task-dot task-dot-${task.status}`} aria-hidden="true"><Circle size={12} /></span>}
                  trailing={<span className="task-list-id">#{task.public_id}</span>}
                />
              );
            })}
          </div>
        </section>
      )}
      main={(
        <div className="main-pane config-main tasks-main">
          {showSettings ? (
            settings ? (
              <TaskSettings
                settings={settings}
                agents={agents}
                saving={busy}
                error={settingsError}
                onSave={handleSettingsSave}
                onBack={() => setShowSettings(false)}
              />
            ) : (
              <div className="page-recovery" role={settingsLoading ? 'status' : 'alert'}>
                <span>{settingsLoading ? t('sidebar.loading') : (settingsError || t('tasks.loadFailed'))}</span>
                {!settingsLoading ? (
                  <Button type="button" onClick={() => setSettingsLoadAttempt((value) => value + 1)}>
                    {t('common.retry')}
                  </Button>
                ) : null}
              </div>
            )
          ) : selectedTask ? (
            <TaskDetail
              task={selectedTask}
              agents={agents}
              runs={runs}
              saving={busy}
              running={running}
              runsLoading={runsLoading}
              error={detailError}
              onSave={handleSave}
              onDelete={() => void handleDelete()}
              onRun={handleRun}
              onCancelRun={(run) => handleCancelRun(run)}
              onReopen={() => handleStatus('open')}
              onComplete={() => handleStatus('done')}
              onOpenConversation={onOpenConversation}
              onBack={onBackToList}
            />
          ) : (
            <>
              <PaneHeader
                className="config-page-header"
                title={t('tasks.title')}
                description={t('tasks.description')}
              />
              <EmptyState
                icon={<ListTodo size={30} />}
                title={t('tasks.emptySelect')}
                description={t('tasks.emptySelectHint')}
              />
            </>
          )}
        </div>
      )}
    />
  );
}
